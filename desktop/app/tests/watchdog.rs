#![cfg(windows)]

use std::{process::Stdio, time::Duration};

use anyhow::{Context as _, Result, ensure};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    process::Command,
    time::timeout,
};
use uuid::Uuid;

#[tokio::test]
async fn helper_confirms_identity_and_exits_on_disarm_or_broken_parent_stream() -> Result<()> {
    for disarm in [true, false] {
        let dir = tempfile::tempdir()?;
        let id = Uuid::new_v4();
        let mut child = Command::new(env!("CARGO_BIN_EXE_verge-gpui-service"))
            .env("LOCALAPPDATA", dir.path())
            .arg("--watch-proxy")
            .arg(id.to_string())
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut output = child.stdout.take().context("Missing output")?;
        let mut ack = [0; 16];
        timeout(Duration::from_secs(5), output.read_exact(&mut ack)).await??;
        assert_eq!(id.as_bytes(), &ack);
        let mut input = child.stdin.take().context("Missing input")?;
        ensure!(child.try_wait()?.is_none());
        if disarm {
            input.write_all(&[1]).await?;
        }
        drop(input);
        ensure!(timeout(Duration::from_secs(5), child.wait()).await??.success());
        ensure!(dir.path().read_dir()?.next().is_none());
    }
    Ok(())
}
