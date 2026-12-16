use serde::Deserialize;
use std::env;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use windows::core::HSTRING;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    OpenEventW, SetEvent, CREATE_NO_WINDOW, EVENT_MODIFY_STATE,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const MANIFEST: &str = "POMDESK_UPDATE_MANIFEST";
const READY_EVENT: &str = "POMDESK_UPDATE_READY";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    version: String,
    sha256: String,
}

pub struct Package {
    zip: PathBuf,
    pub version: String,
    pub sha256: String,
}

fn worker(script: &str) -> Result<Command, String> {
    let pwsh = PathBuf::from(env::var_os("ProgramFiles").ok_or("找不到 Program Files")?)
        .join(r"PowerShell\7\pwsh.exe");
    if !pwsh.is_file() {
        return Err("更新需要 PowerShell 7。请安装到 Program Files 下的 PowerShell\\7。".into());
    }
    let mut command = Command::new(pwsh);
    command
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ]);
    Ok(command)
}

fn read_release(data: &[u8]) -> Result<Release, String> {
    let release: Release = serde_json::from_slice(data).map_err(|_| "更新清单格式错误")?;
    version(&release.version)?;
    if release.sha256.len() != 64 || !release.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("无效的 SHA-256 摘要".into());
    }
    Ok(release)
}

pub(crate) fn version(s: &str) -> Result<[u16; 3], String> {
    let mut parts = s.split('.');
    let mut result = [0; 3];
    for value in &mut result {
        let part = parts.next().unwrap_or_default();
        *value = part.parse().map_err(|_| "无效的版本号")?;
        if part != value.to_string() {
            return Err("无效的版本号".into());
        }
    }
    if parts.next().is_some() {
        return Err("无效的版本号".into());
    }
    Ok(result)
}

pub fn check() -> Result<String, String> {
    if env::var_os(MANIFEST).is_none_or(|v| v.is_empty()) {
        return Ok(format!(
            "当前版本 {VERSION}。未配置更新源，可选择本地更新包。"
        ));
    }
    let mut request = worker(include_str!("updates/check.ps1"))?;
    // HttpClient gives these variables precedence over Windows proxy settings.
    for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"] {
        request.env_remove(key);
    }
    let output = request.output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("无法读取更新清单。请检查 HTTPS 地址、系统代理和网络连接。".into());
    }
    let release = read_release(&output.stdout)?;
    if version(&release.version)? <= version(VERSION)? {
        return Ok(format!("当前版本 {VERSION}。更新源没有更高版本。"));
    }
    Ok(format!(
        "发现版本 {}，当前版本 {VERSION}。请从可信来源获取本地包并核对 SHA-256。\n{}",
        release.version, release.sha256
    ))
}

fn local_worker(zip: &Path) -> Result<Command, String> {
    let mut command = worker(include_str!("updates/install.ps1"))?;
    command
        .env("POMDESK_ZIP", zip)
        .env("POMDESK_CURRENT", VERSION)
        .env_remove("POMDESK_INSTALL_PID");
    Ok(command)
}

pub fn inspect(zip: &Path) -> Result<Package, String> {
    let output = local_worker(zip)?.output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(worker_error(&output.stdout));
    }
    let release = read_release(&output.stdout)?;
    Ok(Package {
        zip: zip.into(),
        version: release.version,
        sha256: release.sha256,
    })
}

fn worker_error(data: &[u8]) -> String {
    let text = String::from_utf8_lossy(data);
    let message = text.trim();
    if message.is_empty() {
        "更新准备失败，请检查 PowerShell 7 和目录权限。".into()
    } else {
        message.to_owned()
    }
}

impl Package {
    /// Only call after confirmation and backup. On success the host must quit normally.
    pub fn install(self, config_dir: &Path) -> Result<(), String> {
        let mut child = local_worker(&self.zip)?
            .env("POMDESK_INSTALL_PID", std::process::id().to_string())
            .env("POMDESK_CONFIG", config_dir)
            .env("POMDESK_PIN", self.sha256)
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut first = String::new();
        let mut pipe = BufReader::new(child.stdout.take().unwrap());
        pipe.read_line(&mut first).map_err(|e| e.to_string())?;
        if first.trim_end() == "READY" {
            return Ok(());
        }
        Err(worker_error(first.as_bytes()))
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
    fn manifest_contains_only_a_version_and_digest() {
        let digest = "ad".repeat(32);
        let metadata = format!(r#""version":"1.10.0","sha256":"{digest}""#);
        let release = read_release(format!("{{{metadata}}}").as_bytes()).unwrap();
        assert!(version(&release.version).unwrap() > version("1.9.0").unwrap());
        for invalid in [
            format!(r#"{{{metadata},"command":"run"}}"#),
            format!(r#"{{{metadata},"version":"1.11.0"}}"#),
            format!("{{{metadata}}}").replace(&digest, "123"),
            format!("{{{metadata}}}").replace("1.10.0", "1.10.0-beta"),
        ] {
            assert!(read_release(invalid.as_bytes()).is_err());
        }
    }
}
