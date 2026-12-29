#![cfg(windows)]

mod support;
use support::mixed_port;

use std::{fs::File, os::windows::fs::OpenOptionsExt as _, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, ensure};
use clash_verge_app::{Activity, ChainAction, Client, Command, Mode, Options, Session, Snapshot, Status, group};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    runtime::Handle,
    time::timeout,
};

fn options(dir: &tempfile::TempDir) -> Result<Options> {
    Ok(Options {
        binary: std::env::var_os("MIHOMO_TEST_BINARY")
            .context("Set MIHOMO_TEST_BINARY")?
            .into(),
        data_dir: dir.path().to_owned(),
    })
}

async fn wait(client: &Client, predicate: impl Fn(&Snapshot) -> bool + Send + Sync) -> Result<Arc<Snapshot>> {
    let mut states = client.subscribe();
    let state = Arc::clone(
        &*timeout(
            Duration::from_secs(15),
            states.wait_for(|s| s.status == Status::Failed || predicate(s)),
        )
        .await
        .with_context(|| {
            let s = client.current();
            format!(
                "Timed out. {:?} {:?} {} active, {} closed",
                s.error,
                s.stream_error,
                s.connections.len(),
                s.closed.len()
            )
        })??,
    );
    ensure!(state.status != Status::Failed, "{:?}", state.error);
    Ok(state)
}

async fn send(client: &Client, command: Command) -> Result<()> {
    let reply = client.request(client.current().generation, command)?;
    timeout(Duration::from_secs(25), reply).await??
}

fn select(node: &str) -> Command {
    Command::Select {
        group: "默认策略".to_owned(),
        node: Some(node.to_owned()),
    }
}

fn selected(state: &Snapshot) -> Option<&str> {
    group(state.view.as_deref()?, "默认策略")?.now.as_deref()
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn isolated_sessions_never_apply_saved_network_preferences_or_privileged_commands() -> Result<()> {
    use clash_verge_app::{ProxyMode, ServiceAction, ServiceStatus, TunRouting, TunStack};

    let dir = tempfile::tempdir()?;
    let fixture = serde_json::json!({
        "version": 1, "active": 0, "port": 0,
        "profiles": [{"name": "fixture", "source": "rules: ['MATCH,DIRECT']", "mode": null, "choices": {}}],
        "network": {"proxy":"pac", "tun":true, "service":true, "resume":true}
    });
    std::fs::write(dir.path().join("client.json"), serde_json::to_vec(&fixture)?)?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    let initial = wait(client, |s| s.status == Status::Running).await?;
    assert_eq!(initial.network.service, ServiceStatus::Isolated);
    assert!(!initial.network.tun && !initial.network.service_mode);
    assert_eq!(initial.network.proxy, ProxyMode::Off);
    for command in [
        Command::SetSystemProxy(ProxyMode::Pac),
        Command::SetSystemProxy(ProxyMode::Manual),
        Command::SetTun(true),
        Command::SetServiceMode(true),
        Command::ManageService(ServiceAction::Install),
        Command::ResumeNetwork(true),
    ] {
        assert!(send(client, command).await.is_err());
        assert_eq!(client.current().generation, initial.generation);
    }
    send(client, Command::SetBypass("*.example.invalid".into())).await?;
    send(client, Command::SetTunStack(TunStack::System)).await?;
    let routing = TunRouting::parse("1420", false, "192.0.2.0/24")?;
    send(client, Command::SetTunRouting(routing.clone())).await?;
    send(client, Command::Restart).await?;
    let state = client.current();
    assert_eq!(state.network.stack, TunStack::System);
    assert_eq!(state.network.routing, routing);
    assert_eq!(state.network.bypass, "*.example.invalid");
    assert_eq!(state.network.proxy, ProxyMode::Off);
    assert!(!state.network.tun && !state.network.service_mode);
    assert!(!dir.path().join("proxy-lease.json").exists());
    assert!(!dir.path().join("proxy.lock").exists());
    session.shutdown().await
}

async fn respond(listener: &TcpListener, status: &str, body: &str) -> Result<()> {
    let (mut socket, _) = timeout(Duration::from_secs(5), listener.accept()).await??;
    let mut request = [0; 1024];
    let read = timeout(Duration::from_secs(5), socket.read(&mut request)).await??;
    ensure!(
        request[..read].starts_with(b"GET /subscription?token=private-test "),
        "Unexpected request"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: text/yaml; charset=utf-8\r\nSubscription-Userinfo: upload=2; download=4; total=1024; expire=10000\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY and bundled databases"]
async fn subscription_geo_rules_survive_updates_and_cached_database_damage() -> Result<()> {
    let dir = tempfile::Builder::new().prefix("GPUI 订阅 ").tempdir()?;
    let runtime = dir.path().join("mihomo");
    let database = runtime.join("Country.mmdb");
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    let ready = wait(client, |s| s.status == Status::Running).await?;
    let provider = TcpListener::bind(("127.0.0.1", 0)).await?;
    let url = format!("http://{}/subscription?token=private-test", provider.local_addr()?);
    let source = "proxies: []\nrules: ['GEOSITE,cn,DIRECT','IP-ASN,13335,DIRECT,no-resolve','GEOIP,CN,DIRECT,no-resolve','MATCH,DIRECT']\n";
    let answer = client.request(ready.generation, Command::Subscribe(url.clone()))?;
    respond(&provider, "503 Service Unavailable", "").await?;
    let error = answer.await?.unwrap_err().to_string();
    assert!(error.contains("503") && !error.contains("private-test"));
    assert!(client.current().error.is_none());
    assert_eq!(client.current().active, ready.active);
    let answer = client.request(ready.generation, Command::Subscribe(url))?;
    respond(&provider, "200 OK", source).await?;
    answer.await??;
    assert!(client.current().subscribed);
    assert_eq!(client.current().rules.len(), 4);
    let answer = client.request(client.current().generation, Command::UpdateSubscription)?;
    respond(&provider, "200 OK", &format!("geodata-mode: true\n{source}")).await?;
    answer.await??;
    assert!(client.current().excluded.is_empty());
    assert_eq!(client.current().rules.len(), 4);
    session.shutdown().await?;
    std::fs::write(&database, b"invalid MMDB")?;
    std::fs::remove_file(runtime.join("geosite.dat"))?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let restored = wait(&session.client, |s| s.status == Status::Running).await?;
    assert!(restored.subscribed);
    assert_eq!(restored.rules.len(), 4);
    for name in ["Country.mmdb", "geosite.dat"] {
        assert_eq!(
            std::fs::metadata(runtime.join(name))?.len(),
            std::fs::metadata(options(&dir)?.binary.with_file_name(name))?.len()
        );
    }
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn subscription_updates_are_bounded_by_the_active_profile() -> Result<()> {
    use clash_verge_app::{DnsMode, DnsSettings};
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    let ready = wait(client, |state| state.status == Status::Running).await?;
    let provider = TcpListener::bind(("127.0.0.1", 0)).await?;
    let url = format!("http://{}/subscription?token=private-test", provider.local_addr()?);
    let source = "proxies: []\nrules: ['MATCH,DIRECT']\n";
    let answer = client.request(ready.generation, Command::Subscribe(url))?;
    respond(&provider, "200 OK", source).await?;
    answer.await??;
    let imported = client.current();
    assert!(imported.subscribed);
    assert_eq!(imported.usage.context("Missing usage")?.used, 6);
    assert_eq!(imported.profiles[1], "127.0.0.1");
    let summary = &imported.profile_info[imported.active];
    assert_eq!(summary.host.as_deref(), Some("127.0.0.1"));
    assert!(summary.updated.is_some());
    assert_eq!(summary.usage.context("Missing summary usage")?.used, 6);
    let dns = DnsSettings::parse(DnsMode::RedirHost, "192.0.2.53;2001:db8::53")?;
    send(client, Command::SetTunDns(dns.clone())).await?;
    assert_eq!(client.current().network.dns, dns);
    let answer = client.request(imported.generation, Command::UpdateSubscription)?;
    respond(&provider, "403 Forbidden", "private-test").await?;
    let error = answer.await?.expect_err("HTTP failure must be reported");
    assert!(!format!("{error:#}").contains("private-test"));
    assert_eq!(&*client.current().source, source);
    let fresh = "proxies: []\nrules: ['MATCH,REJECT']\n";
    let answer = client.request(imported.generation, Command::UpdateSubscription)?;
    respond(&provider, "200 OK", fresh).await?;
    answer.await??;
    assert_eq!(&*client.current().source, fresh);
    assert_eq!(client.current().network.dns, dns);
    let answer = client.request(client.current().generation, Command::UpdateSubscription)?;
    send(client, Command::ActivateProfile(0)).await?;
    respond(&provider, "200 OK", source).await?;
    assert!(answer.await?.is_err());
    assert!(!client.current().subscribed);
    assert_eq!(client.current().network.dns, DnsSettings::default());
    send(client, Command::ActivateProfile(1)).await?;
    assert_eq!(&*client.current().source, fresh);
    assert_eq!(client.current().network.dns, dns);
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn batch_updates_validate_before_replacing_any_profiles() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    wait(client, |s| s.status == Status::Running).await?;
    let first = TcpListener::bind(("127.0.0.1", 0)).await?;
    let second = TcpListener::bind(("127.0.0.1", 0)).await?;
    let original = "proxies: []\nrules: ['MATCH,DIRECT']\n";
    let next = "proxies: []\nrules: ['MATCH,REJECT']\n";
    for provider in [&first, &second] {
        let url = format!("http://{}/subscription?token=private-test", provider.local_addr()?);
        let reply = client.request(client.current().generation, Command::Subscribe(url))?;
        respond(provider, "200 OK", original).await?;
        reply.await??;
    }
    let edit = clash_verge_app::ProfileInput {
        index: Some(2),
        name: "My subscription".into(),
        description: "Private notes".into(),
        url: None,
    };
    send(client, Command::ConfigureProfile(edit.clone())).await?;
    assert_eq!(client.current().profiles[2], "My subscription");
    let mut replacement = edit;
    replacement.url = Some(format!(
        "http://{}/subscription?token=private-test",
        first.local_addr()?
    ));
    let reply = client.request(client.current().generation, Command::ConfigureProfile(replacement))?;
    respond(&first, "200 OK", "rules: ['MATCH,missing']").await?;
    assert!(reply.await?.is_err());
    assert_eq!(&*client.current().source, original);
    send(client, Command::SetHomeGroup("DIRECT".into())).await?;
    let update = Command::UpdateSubscriptions(vec![1, 2]);
    let reply = client.request(client.current().generation, update.clone())?;
    respond(&first, "200 OK", "proxies: []\nrules: ['MATCH,missing']\n").await?;
    respond(&second, "200 OK", next).await?;
    assert!(reply.await?.is_err());
    assert_eq!(&*client.current().source, original);
    assert_eq!(client.current().active, 2);
    let reply = client.request(client.current().generation, update)?;
    respond(&first, "200 OK", next).await?;
    respond(&second, "200 OK", next).await?;
    reply.await??;
    assert_eq!(&*client.current().source, next);
    assert_eq!(client.current().home_group, "DIRECT");
    assert_eq!(client.current().profiles[2], "My subscription");
    assert_eq!(
        client.current().profile_info[2].description.as_deref(),
        Some("Private notes")
    );
    assert!(!std::fs::read_to_string(dir.path().join("client.json"))?.contains("Private notes"));
    let yaml = client.current().runtime_yaml()?;
    assert!(yaml.contains("MATCH,REJECT"));
    assert!(!yaml.contains("private-test"));
    assert!(send(client, Command::RemoveProfiles(vec![1, 2])).await.is_err());
    assert_eq!(client.current().profiles.len(), 3);
    send(client, Command::RemoveProfiles(vec![0, 1])).await?;
    assert_eq!(client.current().active, 0);
    assert_eq!(client.current().profiles.len(), 1);
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn desktop_layout_and_local_profiles_survive_a_restart_without_network_takeover() -> Result<()> {
    use clash_verge_app::{Check, Layout, MenuIcons};
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    let ready = wait(client, |state| state.status == Status::Running).await?;
    assert_eq!(ready.layout, Layout::default());
    assert!(send(client, Command::Check(Check::Sites(None))).await.is_err());
    assert!(client.current().diagnostics.running.is_none());
    let mut layout = Layout {
        collapsed: true,
        icons: MenuIcons::Colorful,
        ..Layout::default()
    };
    layout.table = true;
    layout.columns[5] = false;
    layout.column_order.swap(1, 3);
    layout.order.swap(1, 2);
    layout.home[3] = false;
    send(client, Command::SetLayout(layout)).await?;
    assert_eq!(client.current().generation, ready.generation);
    assert!(send(client, Command::NewProfile("  ".into())).await.is_err());
    send(client, Command::NewProfile(" Local test ".into())).await?;
    let generation = client.current().generation;
    send(client, Command::MoveProfile { from: 0, to: 1 }).await?;
    assert_eq!(client.current().active, 0);
    assert_eq!(client.current().profiles[0], "Local test");
    assert!(client.request(generation, Command::ActivateProfile(1))?.await?.is_err());
    send(client, Command::MoveProfile { from: 0, to: 1 }).await?;
    assert_eq!(client.current().active, 1);
    session.shutdown().await?;
    let reopened = Session::start(&Handle::current(), options(&dir)?)?;
    let restored = wait(&reopened.client, |state| state.status == Status::Running).await?;
    assert_eq!(restored.layout, layout);
    assert_eq!(restored.profiles[restored.active], "Local test");
    assert!(restored.profile_info[restored.active].updated.is_some());
    assert!(!restored.subscribed);
    assert_eq!(restored.mixed_port, 0);
    reopened.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn imported_groups_follow_the_active_profile_and_restore_automatic_selection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    let ready = wait(client, |s| s.status == Status::Running).await?;
    let test_url = TcpListener::bind(("127.0.0.1", 0)).await?;
    let file = dir.path().join("本地 测试.yaml");
    let yaml = format!(
        "proxy-groups:
  - name: 默认策略
    type: select
    proxies: [DIRECT, 子组 A, 自动选择]
  - name: 子组 A
    type: select
    proxies: [DIRECT, REJECT]
  - name: 自动选择
    type: url-test
    proxies: [DIRECT, REJECT]
    url: http://{}/
    interval: 300
rules:
  - MATCH,默认策略",
        test_url.local_addr()?
    );
    tokio::fs::write(&file, yaml).await?;
    send(client, Command::ImportFile(file)).await?;
    assert_eq!(client.current().profiles[1], "本地 测试");
    let imported = client.current();
    let view = imported.view.as_deref().context("Missing imported view")?;
    ensure!(
        ["默认策略", "子组 A", "自动选择"]
            .iter()
            .all(|name| group(view, name).is_some()),
        "Incomplete imported view: {} groups, {} records, {} rules",
        view.groups.len(),
        view.records.len(),
        imported.rules.len()
    );
    assert!(client.request(ready.generation, select("DIRECT"))?.await?.is_err());
    let choose = |name: &str, node: Option<&str>| Command::Select {
        group: name.to_owned(),
        node: node.map(str::to_owned),
    };
    send(client, choose("子组 A", Some("REJECT"))).await?;
    assert_eq!(selected(&client.current()), Some("子组 A"));
    send(client, choose("自动选择", Some("DIRECT"))).await?;
    assert_eq!(selected(&client.current()), Some("自动选择"));
    send(client, choose("自动选择", None)).await?;
    send(client, Command::FollowParent(false)).await?;
    send(client, choose("子组 A", Some("DIRECT"))).await?;
    assert_eq!(selected(&client.current()), Some("自动选择"));
    send(client, Command::ActivateProfile(0)).await?;
    assert_eq!(selected(&client.current()), Some("DIRECT"));
    send(client, Command::RemoveProfile(1)).await?;
    assert_eq!(client.current().profiles.len(), 1);
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn fallback_changes_are_visible_without_a_manual_refresh() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    wait(client, |s| s.status == Status::Running).await?;
    let primary = TcpListener::bind(("127.0.0.1", 0)).await?;
    let destination = TcpListener::bind(("127.0.0.1", 0)).await?;
    let yaml = format!(
        "proxies:
  - {{name: 首选, type: http, server: 127.0.0.1, port: {}}}
proxy-groups:
  - name: 默认策略
    type: fallback
    proxies: [首选, DIRECT]
    url: http://{}/check
    interval: 60
    lazy: false
rules:
  - MATCH,默认策略",
        primary.local_addr()?.port(),
        destination.local_addr()?
    );
    send(client, Command::SaveProfile(yaml)).await?;
    let initial = client.current();
    assert_eq!(selected(&initial), Some("首选"));
    let (connection, _) = timeout(Duration::from_secs(5), primary.accept()).await??;
    drop(primary);
    drop(connection);
    let (mut direct, _) = timeout(Duration::from_secs(5), destination.accept()).await??;
    let mut bytes = [0u8; 1024];
    timeout(Duration::from_secs(5), direct.read(&mut bytes)).await??;
    direct
        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        .await?;
    let updated = wait(client, |s| selected(s) == Some("DIRECT")).await?;
    assert_eq!(updated.generation, initial.generation);
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn selections_survive_restart_and_stale_commands_are_rejected() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    client.set_activity(Activity::Dashboard);
    let ready = wait(client, |s| !s.traffic.is_empty() && s.memory > 0).await?;
    assert!(Session::start(&Handle::current(), options(&dir)?).is_err());
    assert_eq!(selected(&ready), Some("DIRECT"));
    assert!(!ready.version.is_empty());
    assert_eq!(ready.mixed_port, 0);
    assert_eq!(ready.rules.len(), 1);
    let first = client.request(ready.generation, select("REJECT"))?;
    let second = client.request(ready.generation, select("DIRECT"))?;
    let last = client.request(ready.generation, select("REJECT-DROP"))?;
    first.await??;
    second.await??;
    last.await??;
    assert_eq!(selected(&client.current()), Some("REJECT-DROP"));
    send(client, Command::SetMode(Mode::Global)).await?;
    let stale = client.current().generation;
    send(client, Command::Restart).await?;
    assert!(client.request(stale, select("DIRECT"))?.await?.is_err());
    assert_eq!(client.current().mode, Mode::Global);
    assert_eq!(selected(&client.current()), Some("REJECT-DROP"));
    assert!(send(client, Command::SaveProfile("rules: [".to_owned())).await.is_err());
    assert_eq!(client.current().status, Status::Running);
    assert!(
        send(client, Command::SaveProfile("rules: ['MATCH,missing']".to_owned()))
            .await
            .is_err()
    );
    assert_eq!(selected(&client.current()), Some("REJECT-DROP"));
    let blocked = File::options()
        .read(true)
        .share_mode(1)
        .open(dir.path().join("client.json"))?;
    let error = send(client, select("DIRECT")).await.expect_err("write should fail");
    assert!(error.to_string().contains("not saved"));
    assert_eq!(selected(&client.current()), Some("DIRECT"));
    drop(blocked);
    session.shutdown().await?;
    let reopened = Session::start(&Handle::current(), options(&dir)?)?;
    let restored = wait(&reopened.client, |s| s.status == Status::Running).await?;
    assert_eq!(selected(&restored), Some("REJECT-DROP"));
    reopened.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn failed_profile_commit_restores_the_last_saved_session_and_port() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    wait(client, |s| s.status == Status::Running).await?;
    let port = mixed_port()?;
    send(client, Command::SetPort(port)).await?;
    send(client, select("REJECT")).await?;
    let original = client.current();
    let file = dir.path().join("client.json");
    let saved = tokio::fs::read(&file).await?;
    let _lock = File::options().read(true).share_mode(1).open(&file)?;
    let change = Command::SaveProfile("rules: ['MATCH,DIRECT']".to_owned());
    let error = send(client, change.clone()).await.expect_err("locked file");
    assert!(error.to_string().contains("client.json"));
    let restored = client.current();
    assert_eq!(restored.status, Status::Running);
    assert_eq!(restored.mixed_port, port);
    assert_eq!(restored.source, original.source);
    assert_eq!(selected(&restored), Some("REJECT"));
    TcpStream::connect(("127.0.0.1", port)).await?;
    send(client, Command::Stop).await?;
    assert!(send(client, change).await.is_err());
    assert_eq!(client.current().status, Status::Stopped);
    assert_eq!(client.current().source, original.source);
    assert_eq!(tokio::fs::read(&file).await?, saved);
    assert!(!dir.path().join("config.yaml").exists());
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn chains_restore_selections_and_reject_incomplete_paths() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    wait(client, |s| s.status == Status::Running).await?;
    let entry = TcpListener::bind(("127.0.0.1", 0)).await?;
    let exit = TcpListener::bind(("127.0.0.1", 0)).await?;
    let source = format!(
        "proxies:
  - {{name: 入口, type: http, server: 127.0.0.1, port: {}}}
  - {{name: 出口, type: http, server: 127.0.0.1, port: {}}}
proxy-groups:
  - {{name: 默认策略, type: select, proxies: [DIRECT, 入口, 出口]}}
rules: ['MATCH,默认策略']",
        entry.local_addr()?.port(),
        exit.local_addr()?.port()
    );
    send(client, Command::SaveProfile(source.clone())).await?;
    let chain = |action| Command::SetChain {
        group: "默认策略".to_owned(),
        action,
    };
    let connect = |node: &str| chain(ChainAction::Connect(vec![node.to_owned(), "出口".to_owned()]));
    assert!(send(client, connect("missing")).await.is_err());
    send(client, connect("入口")).await?;
    let state = client.current();
    let name = state.chains["默认策略"].name.to_string();
    assert_eq!(selected(&state), Some(name.as_str()));
    send(client, select(&name)).await?;
    assert_eq!(state.generation, client.current().generation);
    assert_eq!(&*state.source, source);
    let view = state.view.as_deref().context("Missing view")?;
    let record = view
        .records
        .values()
        .find(|record| record.name == name.as_str())
        .context("Missing chain")?;
    assert_eq!(record.dialer_proxy.as_deref(), Some("入口"));
    send(client, chain(ChainAction::Disconnect)).await?;
    assert_eq!(selected(&client.current()), Some("DIRECT"));
    send(client, select(&name)).await?;
    assert_eq!(selected(&client.current()), Some(name.as_str()));
    send(client, select("出口")).await?;
    assert_eq!(selected(&client.current()), Some("出口"));
    send(client, select(&name)).await?;
    send(client, Command::Restart).await?;
    assert_eq!(selected(&client.current()), Some(name.as_str()));
    let reduced = source
        .lines()
        .filter(|line| !line.contains("name: 入口"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("DIRECT, 入口,", "DIRECT,");
    send(client, Command::SaveProfile(reduced)).await?;
    let unavailable = client.current();
    assert_eq!(selected(&unavailable), Some(name.as_str()));
    let view = unavailable.view.as_deref().context("Missing reduced view")?;
    assert!(
        view.records
            .values()
            .any(|record| record.name == name.as_str() && record.proxy_type == "Reject")
    );
    send(client, chain(ChainAction::Delete)).await?;
    assert!(client.current().chains.is_empty());
    assert_eq!(selected(&client.current()), Some("出口"));
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn delay_tests_are_filtered_cancelable_and_scoped_to_the_core() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    wait(client, |s| s.status == Status::Running).await?;
    let target = TcpListener::bind(("127.0.0.1", 0)).await?;
    let measure = Command::MeasureDelay {
        group: "默认策略".to_owned(),
        filter: "direct".to_owned(),
        url: format!("http://{}/status?a=1&b=2", target.local_addr()?),
    };
    send(client, measure.clone()).await?;
    let (mut socket, _) = timeout(Duration::from_secs(5), target.accept()).await??;
    let mut request = [0; 512];
    let count = timeout(Duration::from_secs(5), socket.read(&mut request)).await??;
    assert!(String::from_utf8_lossy(&request[..count]).contains("/status?a=1&b=2 "));
    tokio::time::sleep(Duration::from_millis(15)).await;
    socket
        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        .await?;
    let completed = wait(client, |s| s.delay.as_ref().is_some_and(|report| !report.running)).await?;
    let report = completed.delay.as_deref().context("Missing delay results")?;
    assert_eq!(report.total, 1);
    assert!(report.results["DIRECT"] > 0);
    send(client, measure.clone()).await?;
    let _pending = timeout(Duration::from_secs(5), target.accept()).await??;
    send(client, select("REJECT")).await?;
    send(client, Command::CancelDelay).await?;
    let current = client.current();
    assert_eq!(selected(&current), Some("REJECT"));
    assert!(!current.delay.as_ref().context("Missing canceled report")?.running);
    send(client, measure).await?;
    send(client, Command::Restart).await?;
    assert!(client.current().delay.is_none());
    let profile = "proxy-groups:
  - {name: local, type: select, proxies: [DIRECT]}
  - {name: local-other, type: select, proxies: [DIRECT]}
  - {name: targets, type: select, proxies: [local, local-other]}
rules: ['MATCH,targets']";
    send(client, Command::SaveProfile(profile.into())).await?;
    let nodes = TcpListener::bind(("127.0.0.1", 0)).await?;
    let url = format!("http://{}/status", nodes.local_addr()?);
    for (n, name) in ["local", "local-other"].into_iter().enumerate() {
        send(
            client,
            Command::MeasureNode {
                group: "targets".into(),
                node: name.into(),
                url: url.clone(),
            },
        )
        .await?;
        let (mut socket, _) = timeout(Duration::from_secs(5), nodes.accept()).await??;
        let read = timeout(Duration::from_secs(5), socket.read(&mut request)).await??;
        assert!(String::from_utf8_lossy(&request[..read]).contains("/status "));
        socket
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await?;
        let single = wait(client, |s| s.delay.as_ref().is_some_and(|r| !r.running)).await?;
        let result = single.delay.as_ref().context("Missing single measurement")?;
        assert_eq!(result.target.as_deref(), Some(name));
        assert_eq!(result.results.len(), n + 1);
        assert!(result.results.contains_key("local"));
        assert!(result.results.contains_key(name));
    }
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn simultaneous_sessions_never_share_a_controller_or_take_over_a_listener() -> Result<()> {
    let first_dir = tempfile::tempdir()?;
    let other_dir = tempfile::tempdir()?;
    let first = Session::start(&Handle::current(), options(&first_dir)?)?;
    let other = Session::start(&Handle::current(), options(&other_dir)?)?;
    let running = |state: &Snapshot| state.status == Status::Running;
    wait(&first.client, running).await?;
    wait(&other.client, running).await?;
    let port = mixed_port()?;
    send(&first.client, Command::SetPort(port)).await?;
    send(&first.client, select("REJECT")).await?;
    let original = tokio::fs::read(first_dir.path().join("client.json")).await?;
    let generation = first.client.current().generation;
    let conflicting = other.client.current().generation;
    assert!(send(&other.client, Command::SetPort(port)).await.is_err());
    assert_eq!(other.client.current().generation, conflicting);
    assert_eq!(other.client.current().mixed_port, 0);
    assert_eq!(selected(&other.client.current()), Some("DIRECT"));
    send(&other.client, select("REJECT-DROP")).await?;
    send(&other.client, Command::Restart).await?;
    assert_eq!(selected(&other.client.current()), Some("REJECT-DROP"));
    other.shutdown().await?;
    send(&first.client, Command::Refresh).await?;
    assert_eq!(first.client.current().generation, generation);
    assert_eq!(selected(&first.client.current()), Some("REJECT"));
    assert_eq!(tokio::fs::read(first_dir.path().join("client.json")).await?, original);
    TcpStream::connect(("127.0.0.1", port)).await?;
    first.shutdown().await
}

async fn connect_local(port: u16, echo: &TcpListener) -> Result<(TcpStream, TcpStream)> {
    let destination = echo.local_addr()?;
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await?;
    let request = format!("CONNECT {destination} HTTP/1.1\r\nHost: {destination}\r\n\r\n");
    socket.write_all(request.as_bytes()).await?;
    let (upstream, _) = timeout(Duration::from_secs(5), echo.accept()).await??;
    let mut response = [0u8; 256];
    let read = timeout(Duration::from_secs(5), socket.read(&mut response)).await??;
    assert!(response[..read].starts_with(b"HTTP/1.1 200"));
    Ok((socket, upstream))
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn only_connections_using_the_replaced_node_are_closed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    let ready = wait(client, |s| s.status == Status::Running).await?;
    let routed = TcpListener::bind(("127.0.0.1", 0)).await?;
    let bypass = TcpListener::bind(("127.0.0.1", 0)).await?;
    let source = ready.source.replace(
        "rules:",
        &format!("rules:\n  - DST-PORT,{},DIRECT", bypass.local_addr()?.port()),
    );
    send(client, Command::SaveProfile(source)).await?;
    let port = mixed_port()?;
    send(client, Command::SetPort(port)).await?;
    send(client, Command::ClosePrevious(true)).await?;
    client.set_activity(Activity::Connections);
    let _routed = connect_local(port, &routed).await?;
    let (mut socket, mut upstream) = connect_local(port, &bypass).await?;
    wait(client, |s| s.connections.len() == 2).await?;
    send(client, select("REJECT")).await?;
    let updated = wait(client, |s| s.connections.len() == 1 && s.closed.len() == 1).await?;
    assert!(updated.closed[0].chains.iter().any(|name| name == "默认策略"));
    socket.write_all(b"ok").await?;
    let mut data = [0; 2];
    timeout(Duration::from_secs(3), upstream.read_exact(&mut data)).await??;
    assert_eq!(&data, b"ok");
    session.shutdown().await
}

#[tokio::test]
#[ignore = "requires MIHOMO_TEST_BINARY"]
async fn loopback_connection_stream_and_core_shutdown() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::start(&Handle::current(), options(&dir)?)?;
    let client = &session.client;
    wait(client, |s| s.status == Status::Running).await?;
    let echo = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = mixed_port()?;
    send(client, Command::SetPort(port)).await?;
    client.set_activity(Activity::Logs);
    let mut snapshots = client.subscribe();
    let destination = echo.local_addr()?.to_string();
    let logged = |s: &Snapshot| s.logs.iter().any(|log| log.payload.contains(&destination));
    for _ in 0..20 {
        connect_local(port, &echo).await?;
        if timeout(Duration::from_millis(200), snapshots.wait_for(|s| logged(s)))
            .await
            .is_ok()
        {
            break;
        }
    }
    assert!(logged(&client.current()));
    client.set_activity(Activity::Connections);
    let (mut socket, mut upstream) = connect_local(port, &echo).await?;
    socket.write_all(b"hello").await?;
    let mut data = [0u8; 5];
    timeout(Duration::from_secs(5), upstream.read_exact(&mut data)).await??;
    assert_eq!(&data, b"hello");
    let active = wait(client, |s| !s.connections.is_empty())
        .await
        .context("waiting for connection")?;
    let id = active.connections[0].id.clone();
    send(client, Command::ClearLogs).await?;
    assert!(client.current().logs.is_empty());
    send(client, Command::CloseConnection(Some(id.clone()))).await?;
    wait(client, |s| s.closed.iter().any(|item| item.id == id))
        .await
        .context("waiting for close")?;
    client.set_activity(Activity::Hidden);
    send(client, Command::Stop).await?;
    assert_eq!(client.current().status, Status::Stopped);
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    session.shutdown().await
}
