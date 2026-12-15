//! Thin host for the shared Core. No desktop framework or model transport.
mod agent_cli;
mod gallery_cli;
mod tag_cli;

use anyhow::{Context, Result, bail, ensure};
use huige_core::storage::LocalStore;
use std::ffi::{OsStr, OsString};

/// Also called by the existing desktop binary for command-line compatibility.
pub fn run(flag: &OsStr, mut args: impl Iterator<Item = OsString>) -> Result<()> {
    match flag.to_str() {
        Some("--data-dir") => {
            ensure!(args.next().is_none(), "--data-dir 不接受参数");
            let dir = LocalStore::default_root().context("找不到本地数据目录")?;
            println!("{}", dir.display());
            Ok(())
        }
        Some("tag") => tag_cli::run(args),
        Some("gallery") => gallery_cli::run(args),
        Some("agent") => agent_cli::run(args),
        Some("--help" | "-h") => {
            ensure!(args.next().is_none(), "帮助参数后不接受外部参数");
            println!("{}", usage());
            Ok(())
        }
        _ => bail!("{}", usage()),
    }
}

pub const fn usage() -> &'static str {
    "用法: huige-cli [--data-dir | tag <command> | gallery <command> | agent <command>]"
}
