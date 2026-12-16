use crate::update_files::{assert_local_path, assert_updater, UPDATER};
use crate::update_protocol::{PackageInfo, Release};
use crate::version::newer;
use anyhow::{bail, ensure, Context, Result};
use serde::de::DeserializeOwned;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;
use windows::core::HSTRING;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    OpenEventW, SetEvent, CREATE_NO_WINDOW, EVENT_MODIFY_STATE,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const READY_EVENT: &str = "POMDESK_UPDATE_READY";

pub struct Package {
    path: PathBuf,
    info: PackageInfo,
    setup: bool,
    // Keep signed downloads alive through user confirmation and staging.
    download: Option<TempDir>,
}

fn worker(action: &str, backup: Option<&Path>) -> Result<Command> {
    let exe = env::current_exe()?;
    let app = exe.parent().context("找不到程序目录。")?;
    let mut helper = app.join(UPDATER);
    ensure!(
        helper.is_file(),
        "缺少 pomdesk-updater.exe，请解压同版本完整包。"
    );
    assert_local_path(&helper)?;
    assert_updater(&helper, VERSION)?;
    if let Some(dir) = backup {
        // Windows locks the running image. Run the backup copy instead.
        let copy = dir.join(UPDATER);
        fs::copy(&helper, &copy)?;
        helper = copy;
    }
    let mut cmd = Command::new(helper);
    cmd.creation_flags(CREATE_NO_WINDOW.0)
        .current_dir(app)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .arg(action)
        .env("POMDESK_CURRENT", VERSION)
        .env("POMDESK_APP", app);
    for key in [
        "POMDESK_ZIP",
        "POMDESK_NEXT",
        "POMDESK_CONFIG",
        "POMDESK_INSTALL_PID",
        "POMDESK_SETUP",
        "POMDESK_PIN",
        "POMDESK_RELEASE",
        "POMDESK_DOWNLOAD",
        READY_EVENT,
    ] {
        cmd.env_remove(key);
    }
    Ok(cmd)
}

fn response<T: DeserializeOwned>(cmd: &mut Command) -> Result<T> {
    let output = cmd.output().context("无法启动更新器。")?;
    ensure!(output.status.success(), "{}", worker_error(&output.stdout));
    serde_json::from_slice(&output.stdout).context("更新器返回了无效的响应。")
}

fn validate(version: &str, digest: &str) -> Result<()> {
    ensure!(newer(version, VERSION)?, "需要更高版本的更新包。");
    ensure!(
        digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "无效的 SHA-256 摘要。"
    );
    Ok(())
}

pub fn check() -> Result<Option<Release>> {
    let release: Option<Release> = response(&mut worker("check", None)?)?;
    if let Some(r) = &release {
        validate(&r.version, &r.sha256)?;
    }
    Ok(release)
}

pub fn inspect(path: &Path) -> Result<Package> {
    let info: PackageInfo = response(worker("inspect", None)?.env("POMDESK_ZIP", path))?;
    validate(&info.version, &info.sha256)?;
    Ok(Package {
        path: path.into(),
        info,
        setup: false,
        download: None,
    })
}

pub fn download(release: Release) -> Result<Package> {
    let dir = tempfile::tempdir()?;
    let info: PackageInfo = response(
        worker("download", None)?
            .env("POMDESK_DOWNLOAD", dir.path())
            .env("POMDESK_RELEASE", serde_json::to_string(&release)?),
    )?;
    ensure!(
        info.version == release.version && info.sha256.eq_ignore_ascii_case(&release.sha256),
        "下载结果与发布信息不符。"
    );
    Ok(Package {
        path: dir.path().join(release.filename()),
        info,
        setup: release.installed,
        download: Some(dir),
    })
}

fn worker_error(data: &[u8]) -> String {
    let text = String::from_utf8_lossy(data);
    match text.trim() {
        "" => "更新准备失败，请检查更新器和目录权限。".into(),
        message => message.into(),
    }
}

impl Package {
    pub fn confirmation(&self) -> String {
        let trust = if self.download.is_some() {
            "已验证更新包的发布者签名。"
        } else {
            "请确认本地包来源可信。校验值仅验证文件完整性。"
        };
        format!(
            "安装 PomDesk {} 并重新启动？\n{trust}\n\nSHA-256\n{}",
            self.info.version, self.info.sha256
        )
    }

    /// Only call after confirmation and checkpoint. READY transfers the
    /// backup to the installer and commits the host to a normal exit.
    pub fn install(self, config_dir: &Path) -> Result<()> {
        assert_local_path(config_dir)?;
        let updates = config_dir.join("updates");
        fs::create_dir_all(&updates)?;
        assert_local_path(&updates)?;
        let backup = tempfile::tempdir_in(updates)?;
        let mut child = worker("install", Some(backup.path()))?
            .env("POMDESK_ZIP", &self.path)
            .env("POMDESK_NEXT", &self.info.version)
            .env("POMDESK_SETUP", if self.setup { "1" } else { "0" })
            .env("POMDESK_INSTALL_PID", std::process::id().to_string())
            .env("POMDESK_CONFIG", config_dir)
            .env("POMDESK_PIN", &self.info.sha256)
            .spawn()?;
        let mut first = String::new();
        let mut pipe = BufReader::new(child.stdout.take().context("无法读取更新器输出。")?);
        pipe.read_line(&mut first)?;
        if first.trim_end() == "READY" {
            let _ = backup.keep();
            return Ok(());
        }
        child.wait()?;
        bail!("{}", worker_error(first.as_bytes()))
    }
}

pub fn acknowledge() {
    let Ok(name) = env::var(READY_EVENT) else {
        return;
    };
    if !name
        .strip_prefix(r"Local\PomDesk.Update.")
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return;
    }
    unsafe {
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(name)) {
            let _ = SetEvent(event);
            let _ = CloseHandle(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_stale_or_corrupt_worker_response() {
        let hash = "ad".repeat(32);
        assert!(validate("99.0.0", &hash).is_ok());
        assert!(validate(VERSION, &hash).is_err());
        assert!(validate("99.0.0", "abc").is_err());
        assert!(validate("99.0.0", &"gg".repeat(32)).is_err());
        assert!(serde_json::from_str::<PackageInfo>(&format!(
            r#"{{"version":"99.0.0","sha256":"{hash}","command":"run"}}"#
        ))
        .is_err());
    }
}
