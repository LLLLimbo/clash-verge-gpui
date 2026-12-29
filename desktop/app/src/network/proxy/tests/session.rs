use std::{
    fs::File,
    os::windows::fs::OpenOptionsExt as _,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use tempfile::TempDir;
use tokio::{runtime::Handle, sync::oneshot, time::timeout};

use super::{Mock, ProxyIo as _};
use crate::{
    Client, Command, LanInterface, Options, ProxyMode, ServiceAction, ServiceStatus, Session, Snapshot, Status,
    core::user_sid,
    network::{Network, Platform},
    pipe::Pipe,
    service::{Broker, Endpoint},
};

#[derive(Default)]
struct Desktop {
    conflicting: AtomicBool,
    interfaces: std::sync::Mutex<Vec<LanInterface>>,
    live: AtomicBool,
    control: String,
}

impl Platform for Desktop {
    fn interfaces(&self) -> Result<Vec<LanInterface>> {
        Ok(self.interfaces.lock().expect("test interfaces").clone())
    }

    fn check_clients(&self) -> Result<()> {
        ensure!(!self.conflicting.load(Ordering::SeqCst), "Another client is active");
        Ok(())
    }

    fn status(&self) -> ServiceStatus {
        if self.live.load(Ordering::SeqCst) {
            ServiceStatus::Running
        } else {
            ServiceStatus::Missing
        }
    }

    fn endpoint(&self) -> Result<Endpoint> {
        ensure!(self.status() == ServiceStatus::Running);
        Ok(Endpoint {
            name: self.control.clone(),
            pid: std::process::id(),
        })
    }

    fn manage(&self, _: ServiceAction) -> Result<()> {
        anyhow::bail!("Simulated UAC cancellation")
    }
}

fn options(dir: &TempDir) -> Result<Options> {
    Ok(Options {
        data_dir: dir.path().to_owned(),
        binary: std::env::var_os("MIHOMO_TEST_BINARY").context("Missing core")?.into(),
    })
}

async fn wait(client: &Client, test: impl Fn(&Snapshot) -> bool + Send + Sync) -> Result<()> {
    let mut rx = client.subscribe();
    let state = timeout(
        Duration::from_secs(15),
        rx.wait_for(|snapshot| snapshot.status == Status::Failed || test(snapshot)),
    )
    .await??;
    ensure!(state.status == Status::Running, "{:?}", state.error);
    drop(state);
    Ok(())
}

async fn launch(dir: &TempDir, desktop: Arc<Desktop>, io: &Mock) -> Result<Session> {
    let network = Network {
        platform: Some(desktop),
        proxy: Some(io.controller(dir)),
        state: Default::default(),
    };
    let session = Session::open(&Handle::current(), options(dir)?, network)?;
    wait(&session.client, |s| s.status == Status::Running).await?;
    Ok(session)
}

async fn send(client: &Client, command: Command) -> Result<()> {
    timeout(
        Duration::from_secs(20),
        client.request(client.current().generation, command)?,
    )
    .await??
}

async fn apply_port(client: &Client) -> Result<u16> {
    let port = crate::support::mixed_port()?;
    send(client, Command::SetPort(port)).await?;
    Ok(port)
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn proxy_tracks_the_confirmed_port_rolls_back_and_yields_to_another_client() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let desktop = Arc::new(Desktop::default());
    let io = Mock::default();
    let session = launch(&dir, Arc::clone(&desktop), &io).await?;
    let client = &session.client;
    let port = apply_port(client).await?;
    send(client, Command::SetSystemProxy(ProxyMode::Pac)).await?;
    assert_eq!(client.current().network.proxy, ProxyMode::Pac);
    assert!(io.read()?.url.starts_with("http://127.0.0.1:"));
    send(client, Command::SetBypass("2001:db8::7;*.example.test".into())).await?;
    send(client, Command::SetSystemProxy(ProxyMode::Manual)).await?;
    assert_eq!(io.read()?.server, format!("127.0.0.1:{port}"));
    assert!(io.read()?.bypass.ends_with(";[2001:db8::7];*.example.test"));
    assert_eq!(client.current().network.bypass, "2001:db8::7;*.example.test");
    let next = apply_port(client).await?;
    assert_eq!(io.read()?.server, format!("127.0.0.1:{next}"));
    let lock = File::options()
        .read(true)
        .share_mode(1)
        .open(dir.path().join("client.json"))?;
    assert!(send(client, Command::SetSystemProxy(ProxyMode::Pac)).await.is_err());
    assert_eq!(client.current().network.proxy, ProxyMode::Manual);
    assert_eq!(io.read()?.server, format!("127.0.0.1:{next}"));
    drop(lock);
    send(client, Command::SetBypass("*.internal.invalid".into())).await?;
    assert!(io.read()?.bypass.ends_with(";*.internal.invalid"));
    desktop.conflicting.store(true, Ordering::SeqCst);
    wait(client, |s| {
        s.network.proxy == ProxyMode::Off && s.network.conflict.is_some()
    })
    .await?;
    assert!(!io.read()?.active());
    assert!(send(client, Command::SetSystemProxy(ProxyMode::Manual)).await.is_err());
    desktop.conflicting.store(false, Ordering::SeqCst);
    send(client, Command::SetSystemProxy(ProxyMode::Manual)).await?;
    let lock = File::options()
        .read(true)
        .share_mode(1)
        .open(dir.path().join("client.json"))?;
    assert!(send(client, Command::SetPort(0)).await.is_err());
    assert_eq!(client.current().network.proxy, ProxyMode::Off);
    assert_eq!(client.current().mixed_port, 0);
    assert!(!io.read()?.active());
    drop(lock);
    apply_port(client).await?;
    send(client, Command::SetSystemProxy(ProxyMode::Manual)).await?;
    send(client, Command::SetPort(0)).await?;
    assert!(!io.read()?.active());
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn lan_sharing_coexists_with_another_client_and_closes_on_adapter_change() -> Result<()> {
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::{TcpListener, TcpSocket, TcpStream},
    };
    let dir = tempfile::tempdir()?;
    let desktop = Arc::new(Desktop::default());
    let io = Mock::default();
    let session = launch(&dir, Arc::clone(&desktop), &io).await?;
    let client = &session.client;
    let port = apply_port(client).await?;
    let interface = LanInterface {
        name: "Fixture".into(),
        address: "127.0.0.5/30".parse()?,
        luid: 7,
    };
    let share = Command::SetLan(Some(interface.clone()));
    let first = client.current().generation;
    assert!(send(client, share.clone()).await.is_err());
    desktop.conflicting.store(true, Ordering::SeqCst);
    desktop
        .interfaces
        .lock()
        .expect("test interfaces")
        .push(interface.clone());
    send(client, Command::InspectNetwork).await?;
    let busy = TcpListener::bind(interface.endpoint(port)).await?;
    assert!(send(client, share.clone()).await.is_err());
    assert_eq!(client.current().generation, first);
    assert!(client.current().network.lan.is_none());
    drop(busy);
    send(client, share.clone()).await?;
    assert_eq!(client.current().network.lan.as_ref(), Some(&interface));
    assert!(client.current().network.conflict.is_some());
    assert!(send(client, Command::SetSystemProxy(ProxyMode::Manual)).await.is_err());
    assert_eq!(io.0.lock().expect("mock").writes, 0);
    let inside = TcpSocket::new_v4()?;
    inside.bind("127.0.0.6:0".parse()?)?;
    let mut peer = inside.connect(interface.endpoint(port).into()).await?;
    peer.write_all(&[5, 1, 0]).await?;
    let mut reply = [0u8; 2];
    timeout(Duration::from_secs(2), peer.read_exact(&mut reply)).await??;
    assert_eq!(reply, [5, 0]);
    let outside = TcpSocket::new_v4()?;
    outside.bind("127.0.0.3:0".parse()?)?;
    let mut denied = outside.connect(interface.endpoint(port).into()).await?;
    let received = timeout(Duration::from_secs(2), denied.read(&mut reply)).await??;
    assert_eq!(received, 0, "outside source must be closed before the handshake");
    desktop.conflicting.store(false, Ordering::SeqCst);
    send(client, Command::SetSystemProxy(ProxyMode::Manual)).await?;
    let next = apply_port(client).await?;
    assert_ne!(port, next);
    assert_eq!(io.read()?.server, format!("127.0.0.1:{next}"));
    let _released = TcpListener::bind(interface.endpoint(port)).await?;
    let target = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = target.local_addr()?;
    let mut socket = TcpStream::connect(interface.endpoint(next)).await?;
    socket
        .write_all(format!("CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
        .await?;
    let (mut upstream, _) = timeout(Duration::from_secs(3), target.accept()).await??;
    let mut data = [0u8; 12];
    timeout(Duration::from_secs(2), socket.read_exact(&mut data)).await??;
    assert_eq!(&data, b"HTTP/1.1 200");
    socket.write_all(b"ok").await?;
    timeout(Duration::from_secs(2), upstream.read_exact(&mut reply)).await??;
    assert_eq!(&reply, b"ok");
    desktop.interfaces.lock().expect("test interfaces")[0].luid += 1;
    send(client, Command::InspectNetwork).await?;
    assert!(client.current().network.lan.is_none());
    assert!(client.current().network.notice.is_some());
    assert!(send(client, share.clone()).await.is_err());
    assert_eq!(client.current().network.proxy, ProxyMode::Manual);
    TcpStream::connect(("127.0.0.1", next)).await?;
    drop(TcpListener::bind(interface.endpoint(next)).await?);
    desktop.interfaces.lock().expect("test interfaces")[0] = interface.clone();
    send(client, share.clone()).await?;
    send(client, Command::SetLan(None)).await?;
    assert!(client.current().network.lan.is_none());
    assert_eq!(client.current().mixed_port, next);
    send(client, share).await?;
    send(client, Command::SetPort(0)).await?;
    assert!(client.current().network.lan.is_none());
    assert_eq!(client.current().network.proxy, ProxyMode::Off);
    drop(TcpListener::bind(interface.endpoint(next)).await?);
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn startup_respects_explicit_resume_and_always_releases_the_lease_on_exit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let desktop = Arc::new(Desktop::default());
    let io = Mock::default();
    let session = launch(&dir, Arc::clone(&desktop), &io).await?;
    apply_port(&session.client).await?;
    send(&session.client, Command::SetSystemProxy(ProxyMode::Manual)).await?;
    session.shutdown().await?;
    assert!(!io.read()?.active());
    let session = launch(&dir, Arc::clone(&desktop), &io).await?;
    assert_eq!(session.client.current().network.proxy, ProxyMode::Off);
    send(&session.client, Command::ResumeNetwork(true)).await?;
    send(&session.client, Command::SetSystemProxy(ProxyMode::Pac)).await?;
    session.shutdown().await?;
    assert!(!io.read()?.active());
    let session = launch(&dir, Arc::clone(&desktop), &io).await?;
    assert_eq!(session.client.current().network.proxy, ProxyMode::Pac);
    session.shutdown().await?;
    desktop.conflicting.store(true, Ordering::SeqCst);
    let session = launch(&dir, desktop, &io).await?;
    assert_eq!(session.client.current().network.proxy, ProxyMode::Off);
    assert!(!io.read()?.active());
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn failed_elevation_and_broker_loss_keep_an_unprivileged_core_available() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let service_dir = tempfile::tempdir()?;
    let desktop = Arc::new(Desktop {
        control: Pipe::unique_name(),
        ..Default::default()
    });
    let io = Mock::default();
    let session = launch(&dir, Arc::clone(&desktop), &io).await?;
    let client = &session.client;
    let generation = client.current().generation;
    assert!(send(client, Command::SetServiceMode(true)).await.is_err());
    assert!(send(client, Command::SetTun(true)).await.is_err());
    let result = send(client, Command::ManageService(ServiceAction::Install)).await;
    assert!(result.is_err_and(|error| error.to_string().contains("UAC cancellation")));
    assert_eq!(client.current().generation, generation);
    let server = Broker::new(desktop.control.clone(), user_sid()?, options(&service_dir)?, false)?;
    let (shutdown, stop) = oneshot::channel();
    let broker = tokio::spawn(server.serve(stop));
    desktop.live.store(true, Ordering::SeqCst);
    send(client, Command::InspectNetwork).await?;
    apply_port(client).await?;
    send(client, Command::SetServiceMode(true)).await?;
    assert!(client.current().network.service_mode);
    assert!(send(client, Command::ManageService(ServiceAction::Stop)).await.is_err());
    let lock = File::options()
        .read(true)
        .share_mode(1)
        .open(dir.path().join("client.json"))?;
    assert!(send(client, Command::SetServiceMode(false)).await.is_err());
    assert_eq!(client.current().status, Status::Running);
    assert!(!client.current().network.service_mode);
    drop(lock);
    send(client, Command::SetServiceMode(true)).await?;
    send(client, Command::SetSystemProxy(ProxyMode::Manual)).await?;
    send(client, Command::Refresh).await?;
    desktop.live.store(false, Ordering::SeqCst);
    let _ = shutdown.send(());
    timeout(Duration::from_secs(10), broker).await???;
    wait(client, |s| !s.network.service_mode && s.status == Status::Running).await?;
    ensure!(client.current().network.notice.is_some());
    assert!(!io.read()?.active());
    send(client, Command::Refresh).await?;
    session.shutdown().await
}
