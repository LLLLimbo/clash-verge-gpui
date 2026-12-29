use std::sync::{Arc, Mutex};

use anyhow::{Result, ensure};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
};

use super::{BACKUP, ProxyController, ProxyIo, Record, Settings, bypass_list, recover};
use crate::ProxyMode;

mod session;

#[derive(Default)]
struct Values {
    settings: Settings,
    writes: usize,
    fail_write: bool,
    reject_next: bool,
}

#[derive(Clone, Default)]
struct Mock(Arc<Mutex<Values>>);

impl ProxyIo for Mock {
    fn read(&self) -> Result<Settings> {
        Ok(self.0.lock().expect("mock").settings.clone())
    }

    fn write(&self, settings: &Settings) -> Result<()> {
        let mut state = self.0.lock().expect("mock");
        ensure!(!std::mem::take(&mut state.reject_next), "Simulated policy change");
        state.writes += 1;
        state.settings = settings.clone();
        let fail = std::mem::take(&mut state.fail_write);
        drop(state);
        ensure!(!fail, "Simulated notification failure");
        Ok(())
    }
}

impl Mock {
    fn controller(&self, dir: &TempDir) -> ProxyController {
        ProxyController {
            io: Box::new(self.clone()),
            dir: dir.path().to_owned(),
            lease: None,
            spawn_watchdog: false,
        }
    }
}

#[tokio::test]
async fn compare_before_restore_and_preserve_disabled_windows_fields() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let io = Mock::default();
    let original = Settings {
        flags: 9,
        server: "proxy.example:8181".into(),
        bypass: "*.example".into(),
        url: "https://pac.invalid/disabled".into(),
    };
    io.0.lock().expect("mock").settings = original.clone();
    let mut controller = io.controller(&dir);
    controller
        .acquire(ProxyMode::Manual, 17897, " ::1 ;2001:db8::7;[fd00::2]:443;*.test")
        .await?;
    let actual = io.read()?;
    assert_eq!(actual.server, "127.0.0.1:17897");
    assert!(actual.bypass.ends_with(";[::1];[2001:db8::7];[fd00::2]:443;*.test"));
    assert!(!actual.bypass.split(';').any(|entry| entry == "::1"));
    assert!(io.controller(&dir).acquire(ProxyMode::Pac, 1234, "").await.is_err());
    let backup = std::fs::read_to_string(dir.path().join(BACKUP))?;
    assert!(!backup.contains("example") && !backup.contains("127.0.0.1"));
    assert!(controller.release()?);
    assert!(io.read()? == original);
    assert_eq!(controller.mode(), ProxyMode::Off);
    controller.acquire(ProxyMode::Manual, 17897, "").await?;
    let mut foreign = io.read()?;
    foreign.bypass.push_str(";example.invalid");
    io.0.lock().expect("mock").settings = foreign.clone();
    assert!(controller.verify().is_err());
    assert!(io.read()? == foreign);
    assert_eq!(controller.mode(), ProxyMode::Off);
    assert!(!dir.path().join(BACKUP).try_exists()?);
    assert!(controller.acquire(ProxyMode::Manual, 17897, "").await.is_err());
    assert_eq!(io.0.lock().expect("mock").writes, 3);
    Ok(())
}

#[tokio::test]
async fn only_the_matching_watchdog_recovers_an_abandoned_lease() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let io = Mock::default();
    let mut controller = io.controller(&dir);
    controller.acquire(ProxyMode::Manual, 1234, "").await?;
    let id = Record::load(dir.path())?.expect("encrypted backup").id;
    drop(controller);
    assert!(!recover(&io, dir.path(), Some("old"))?);
    assert!(io.read()?.active());
    assert!(recover(&io, dir.path(), Some(&id))?);
    assert!(!io.read()?.active());
    assert!(!recover(&io, dir.path(), None)?);
    Ok(())
}

#[tokio::test]
async fn committed_write_error_is_rolled_back_and_failed_restore_remains_recoverable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let io = Mock::default();
    let mut controller = io.controller(&dir);
    assert!(controller.acquire(ProxyMode::Manual, 0, "").await.is_err());
    assert!(bypass_list("*.test\nmore").is_err());
    assert!(bypass_list(&"x".repeat(8193)).is_err());
    io.0.lock().expect("mock").fail_write = true;
    assert!(controller.acquire(ProxyMode::Manual, 1234, "").await.is_err());
    assert!(!io.read()?.active());
    assert_eq!(io.0.lock().expect("mock").writes, 2);
    assert!(!dir.path().join(BACKUP).try_exists()?);
    controller.acquire(ProxyMode::Manual, 17897, "").await?;
    io.0.lock().expect("mock").reject_next = true;
    assert!(controller.release().is_err());
    assert!(dir.path().join(BACKUP).try_exists()?);
    assert!(io.read()?.active());
    drop(controller);
    assert!(io.controller(&dir).recover()?);
    assert!(!io.read()?.active());
    Ok(())
}

async fn fetch(url: &str, method: &str, wrong_path: bool) -> Result<String> {
    let (address, name) = url
        .strip_prefix("http://127.0.0.1:")
        .expect("loopback")
        .split_once('/')
        .expect("PAC path");
    let mut stream = TcpStream::connect(("127.0.0.1", address.parse::<u16>()?)).await?;
    let path = if wrong_path { "unknown.pac" } else { name };
    stream
        .write_all(format!("{method} /{path} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
        .await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    Ok(response)
}

#[tokio::test]
async fn pac_is_loopback_only_uses_an_unguessable_path_and_escapes_bypass_entries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let io = Mock::default();
    let mut controller = io.controller(&dir);
    controller
        .acquire(ProxyMode::Pac, 17897, "*.test;a\"b;2001:db8::7")
        .await?;
    let url = io.read()?.url;
    let response = fetch(&url, "GET", false).await?;
    assert!(response.contains("application/x-ns-proxy-autoconfig"));
    assert!(response.contains("PROXY 127.0.0.1:17897"));
    assert!(response.contains(r#""[::1]","::1""#));
    assert!(response.contains(r#""[2001:db8::7]","2001:db8::7""#));
    assert!(response.contains("*.test") && response.contains("a\\\"b"));
    assert!(fetch(&url, "HEAD", false).await?.ends_with("\r\n\r\n"));
    assert!(fetch(&url, "GET", true).await?.contains("404 Not Found"));
    assert!(fetch(&url, "POST", false).await?.contains("404 Not Found"));
    controller.verify()?;
    assert!(controller.release()?);
    Ok(())
}
