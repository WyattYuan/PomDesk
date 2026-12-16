mod install;
mod network;
mod package;
mod signature;
#[path = "../update_files.rs"]
mod update_files;
#[path = "../update_protocol.rs"]
mod update_protocol;
#[path = "../version.rs"]
mod versions;

use anyhow::{bail, ensure, Context, Result};
use std::{env, path::PathBuf, process::ExitCode};
use update_protocol::{PackageInfo, Release};
use versions::{newer, version};

fn path(key: &str) -> Result<PathBuf> {
    Ok(env::var_os(key).context("缺少更新路径。")?.into())
}

fn edition() -> Result<(PathBuf, bool)> {
    let app = path("POMDESK_APP")?;
    update_files::assert_local_path(&app)?;
    let installed =
        app.join("unins000.exe").try_exists()? || app.join("unins000.dat").try_exists()?;
    if installed {
        install::verify_installation(&app, env!("CARGO_PKG_VERSION"))?;
    }
    Ok((app, installed))
}

fn download() -> Result<PackageInfo> {
    let (app, installed) = edition()?;
    let release: Release = serde_json::from_str(&env::var("POMDESK_RELEASE")?)?;
    ensure!(release.installed == installed, "更新包类型与当前安装不符。");
    let destination = path("POMDESK_DOWNLOAD")?;
    update_files::assert_local_path(&destination)?;
    let file = destination.join(release.filename());
    let publisher = app.join("PomDesk.exe");
    network::download(&release, &file)?;
    if installed {
        signature::verify(&file, &publisher)?;
    } else {
        let package = package::verify_signed_payload(&file, env!("CARGO_PKG_VERSION"), &publisher)?;
        ensure!(
            package.sha256.eq_ignore_ascii_case(&release.sha256)
                && package.version == release.version,
            "下载内容与发布信息不符。"
        );
    }
    Ok(PackageInfo {
        version: release.version,
        sha256: release.sha256,
    })
}

fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let action = args.next().context("请在 PomDesk 设置中心启动更新。")?;
    ensure!(args.next().is_none(), "无效的更新参数。");
    let output = match action.to_str() {
        Some("check") => serde_json::to_string(&network::check(edition()?.1)?)?,
        Some("download") => serde_json::to_string(&download()?)?,
        Some("inspect") => {
            ensure!(!edition()?.1, "安装版请通过检查更新获取安装程序。");
            let package =
                package::read_package(&path("POMDESK_ZIP")?, &env::var("POMDESK_CURRENT")?, None)?;
            serde_json::to_string(&PackageInfo {
                version: package.version,
                sha256: package.sha256,
            })?
        }
        Some("install") => return install::run(),
        _ => bail!("未知的更新操作。"),
    };
    println!("{output}");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            println!("错误：{error:#}");
            ExitCode::FAILURE
        }
    }
}
