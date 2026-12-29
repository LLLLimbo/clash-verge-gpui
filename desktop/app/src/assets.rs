use std::{
    fmt::Write as _,
    fs::{self, File},
    io::{self, Read as _},
    path::Path,
};

use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use tempfile::NamedTempFile;

use crate::Options;

const MANIFEST: &str = include_str!("../../mihomo.json");

#[derive(Deserialize)]
pub(crate) struct Database {
    pub(crate) name: String,
    sha256: String,
}

#[derive(Deserialize)]
struct Geodata {
    files: Vec<Database>,
}

pub(crate) fn databases() -> Result<Vec<Database>> {
    #[derive(Deserialize)]
    struct Manifest {
        geodata: Geodata,
    }
    Ok(serde_json::from_str::<Manifest>(MANIFEST)?.geodata.files)
}

fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    let mut input = File::open(path)?;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    let mut digest = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(digest, "{byte:02x}")?;
    }
    Ok(digest)
}

pub(crate) fn verify_core(path: &Path) -> Result<()> {
    let pins: serde_json::Value = serde_json::from_str(MANIFEST)?;
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "x86" => "x86",
        _ => anyhow::bail!("不支持的 Windows 架构"),
    };
    ensure!(
        pins[arch]["executable"] == digest(path)?,
        "内核校验失败，请重新解压完整安装包"
    );
    Ok(())
}

pub(crate) fn stage(source: &Path, dir: &Path) -> Result<NamedTempFile> {
    let mut temp = NamedTempFile::new_in(dir)?;
    io::copy(&mut File::open(source)?, &mut temp)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

impl Database {
    pub(crate) fn stage(&self, program: &Path, dir: &Path) -> Result<NamedTempFile> {
        let file = stage(&program.with_file_name(&self.name), dir)
            .with_context(|| format!("无法准备 {}，请重新解压完整安装包", self.name))?;
        ensure!(
            digest(file.path())? == self.sha256,
            "{} 校验失败，请重新解压完整安装包",
            self.name
        );
        Ok(file)
    }

    fn prepare(&self, program: &Path, dir: &Path) -> Result<()> {
        let target = dir.join(&self.name);
        if target.try_exists()? && digest(&target)? == self.sha256 {
            return Ok(());
        }
        self.stage(program, dir)?
            .persist(target)
            .with_context(|| format!("无法更新 {}，请关闭占用该文件的程序", self.name))?;
        Ok(())
    }
}

pub(crate) fn prepare(mut options: Options, required: bool) -> Result<Options> {
    let files = databases()?;
    if !required && !files.iter().any(|db| options.binary.with_file_name(&db.name).is_file()) {
        return Ok(options);
    }
    options.data_dir.push("mihomo");
    fs::create_dir_all(&options.data_dir)?;
    for db in files {
        db.prepare(&options.binary, &options.data_dir)?;
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_bundle_cannot_overwrite_an_existing_database() -> Result<()> {
        let bundle = tempfile::tempdir()?;
        let work = tempfile::tempdir()?;
        let db = databases()?.remove(0);
        let target = work.path().join(&db.name);
        fs::write(&target, b"previous")?;
        fs::write(bundle.path().join(&db.name), b"incomplete")?;
        assert!(db.prepare(&bundle.path().join("core.exe"), work.path()).is_err());
        assert_eq!(fs::read(target)?, b"previous");
        assert_eq!(fs::read_dir(work.path())?.count(), 1);
        Ok(())
    }
}
