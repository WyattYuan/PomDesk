use super::package::{assert_cli, assert_installed, read_package};
use crate::update_files::{assert_local_path, assert_updater, Identity, UPDATER};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::{env, fs};
use windows::core::{w, Owned, HSTRING, PWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_LOCK_VIOLATION,
    ERROR_SHARING_VIOLATION, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{MoveFileW, FILE_SHARE_READ};
use windows::Win32::System::{
    Com::{CoCreateGuid, CoTaskMemFree},
    Threading::*,
};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DONT_VERIFY};

const CLI: &str = "pomdesk-cli.exe";
const HOST: &str = "PomDesk.exe";
const COMMON: [&str; 3] = ["pomdesk-settings.exe", "NOTICE.txt", HOST];
const DOCUMENTS: [&str; 2] = ["LICENSE", "试用说明.txt"];
const CONFIGS: [&str; 4] = [
    "layout.json",
    "layout.bak",
    "settings.json",
    "config.pending",
];

fn parent_directory(process: HANDLE) -> Result<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )?;
    }
    let exe = PathBuf::from(OsString::from_wide(&buf[..len as usize]));
    ensure!(
        exe.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(HOST)),
        "仅支持更新 PomDesk.exe。"
    );
    assert_local_path(&exe)?;
    Ok(exe.parent().context("找不到安装目录。")?.to_owned())
}

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        info => {
            ensure!(info?.is_file(), "{} 不是普通文件。", path.display());
            assert_local_path(path)?;
            Ok(true)
        }
    }
}

fn installed_files(app: &Path, current: &str, incoming: &[&str]) -> Result<Vec<&'static str>> {
    ensure!(
        Identity::read(&app.join(HOST))?.matches(HOST, current),
        "当前主程序版本与更新请求不符。"
    );
    let mut files = Vec::new();
    for name in DOCUMENTS {
        if present(&app.join(name))? {
            files.push(name);
        }
    }
    ensure!(!files.is_empty(), "当前安装缺少许可文件或试用说明。");
    for name in COMMON {
        ensure!(present(&app.join(name))?, "当前安装缺少 {name}。");
        files.push(name);
    }
    for name in [CLI, UPDATER] {
        let path = app.join(name);
        if present(&path)? {
            ensure!(incoming.contains(&name), "请使用包含 {name} 的完整更新包。");
            if name == CLI {
                assert_cli(&path, current)?;
            } else {
                assert_updater(&path, current)?;
            }
            files.push(name);
        }
    }
    Ok(files)
}

fn clean_command(executable: &Path) -> Command {
    let mut cmd = Command::new(executable);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in [
        "POMDESK_INSTALL_PID",
        "POMDESK_CONFIG",
        "POMDESK_PIN",
        "POMDESK_ZIP",
        "POMDESK_CURRENT",
        "POMDESK_UPDATE_READY",
        "POMDESK_SETUP",
        "POMDESK_NEXT",
        "POMDESK_APP",
        "POMDESK_RELEASE",
        "POMDESK_DOWNLOAD",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

// A signalled process handle does not guarantee that every image mapping
// has been released. Retry only short-lived Windows file access failures.
fn retry_image<T>(mut operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for delay in [20, 40, 80, 160, 320] {
        match operation() {
            Err(e)
                if e.raw_os_error().is_some_and(|code| {
                    [
                        ERROR_ACCESS_DENIED,
                        ERROR_SHARING_VIOLATION,
                        ERROR_LOCK_VIOLATION,
                    ]
                    .iter()
                    .any(|kind| kind.0 == code as u32)
                }) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            result => return result,
        }
    }
    operation()
}

fn launch(app: &Path, signal: Option<&str>) -> Result<Child> {
    let mut cmd = clean_command(&app.join(HOST));
    cmd.current_dir(app);
    if let Some(name) = signal {
        cmd.env("POMDESK_UPDATE_READY", name);
    }
    retry_image(|| cmd.spawn()).context("无法启动 PomDesk.exe")
}

struct Payload {
    version: String,
    files: Vec<&'static str>,
    hashes: super::package::Checksums,
    // Keep the verified installer open without write/delete sharing until it exits.
    setup: Option<(PathBuf, fs::File)>,
}

pub(super) fn verify_installation(app: &Path, version: &str) -> Result<()> {
    let local = unsafe {
        let ptr = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, None)?;
        let path = OsString::from_wide(ptr.as_wide());
        CoTaskMemFree(Some(ptr.0.cast()));
        PathBuf::from(path)
    };
    let expected = local.join(r"Programs\PomDesk");
    ensure!(
        app.as_os_str().eq_ignore_ascii_case(expected.as_os_str())
            && present(&app.join("unins000.exe"))?
            && present(&app.join("unins000.dat"))?,
        "无法确认本用户的 PomDesk 安装目录。"
    );
    for name in ["LICENSE", "NOTICE.txt", "pomdesk-settings.exe"] {
        ensure!(present(&app.join(name))?, "当前安装缺少 {name}。");
    }
    assert_installed(app, version)
}

fn prepare(app: &Path, path: &Path, current: &str, pin: &str, stage: &Path) -> Result<Payload> {
    if env::var_os("POMDESK_SETUP").as_deref() != Some(std::ffi::OsStr::new("1")) {
        ensure!(
            !app.join("unins000.exe").try_exists()? && !app.join("unins000.dat").try_exists()?,
            "安装版不能使用绿色版更新包。"
        );
        let pkg = read_package(path, current, Some((stage, pin)))?;
        return Ok(Payload {
            version: pkg.version,
            files: pkg.files,
            hashes: pkg.hashes,
            setup: None,
        });
    }
    verify_installation(app, current)?;
    let version = env::var("POMDESK_NEXT")?;
    ensure!(
        super::newer(&version, current)?,
        "安装包版本必须高于当前版本。"
    );
    assert_local_path(path)?;
    // Stage the installer before READY. The host removes its download
    // directory on exit, including on a cancelled update.
    ensure!(
        fs::metadata(path)?.len() <= 128 * 1024 * 1024,
        "安装包过大。"
    );
    let staged = stage.join(super::update_protocol::filename(true));
    fs::copy(path, &staged)?;
    let path = staged.as_path();
    let mut file = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)?;
    let mut hash = Sha256::new();
    ensure!(
        (1..=128 * 1024 * 1024).contains(&file.metadata()?.len()),
        "安装包大小无效。"
    );
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    ensure!(
        pin.eq_ignore_ascii_case(&super::package::hex_hash(&hash.finalize())),
        "确认后安装包发生变化。"
    );
    super::signature::verify(path, &app.join(HOST))?;
    Ok(Payload {
        version,
        files: vec![
            "LICENSE",
            CLI,
            UPDATER,
            "pomdesk-settings.exe",
            "NOTICE.txt",
            HOST,
        ],
        hashes: Default::default(),
        setup: Some((path.to_owned(), file)),
    })
}

struct Stage(PathBuf);

impl Drop for Stage {
    fn drop(&mut self) {
        for file in COMMON.into_iter().chain(DOCUMENTS).chain([
            CLI,
            UPDATER,
            super::update_protocol::filename(true),
        ]) {
            let _ = fs::remove_file(self.0.join(file));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

struct Install<'a> {
    app: &'a Path,
    config: &'a Path,
    stage: &'a Path,
    backup: &'a Path,
    installed: &'a [&'static str],
    changed: Vec<&'static str>,
    candidate: Option<Child>,
}

impl Install<'_> {
    fn replace(
        &mut self,
        payload: &Payload,
        current: &str,
        event: HANDLE,
        signal: &str,
    ) -> Result<()> {
        // The host may take up to 30 seconds to exit. Recheck helpers after the wait.
        ensure!(
            installed_files(self.app, current, &payload.files)? == self.installed,
            "等待退出期间安装目录发生变化。"
        );
        for name in CONFIGS {
            let path = self.config.join(name);
            if present(&path)? {
                fs::copy(path, self.backup.join(name))?;
            }
        }
        fs::write(self.backup.join("status.txt"), "正在替换程序文件。")?;
        if let Some((setup, _lock)) = &payload.setup {
            verify_installation(self.app, current)?;
            let mut process = clean_command(setup)
                .current_dir(self.app)
                .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"])
                .spawn()?;
            self.changed.extend_from_slice(&payload.files);
            ensure!(process.wait()?.success(), "安装程序执行失败。");
            verify_installation(self.app, &payload.version)?;
        } else {
            super::package::verify_staged(self.stage, &payload.hashes)?;
            self.replace_portable(&payload.files)?;
        }
        let child = self.candidate.insert(launch(self.app, Some(signal))?);
        let handles = [HANDLE(child.as_raw_handle()), event];
        let result = unsafe { WaitForMultipleObjects(&handles, false, 30_000) };
        ensure!(
            result.0 == WAIT_OBJECT_0.0 + 1 && child.try_wait()?.is_none(),
            "新版启动失败或超时。"
        );
        Ok(())
    }

    fn replace_portable(&mut self, files: &[&'static str]) -> Result<()> {
        for &name in files {
            let src = self.stage.join(name);
            let dest = self.app.join(name);
            if self.installed.contains(&name) {
                retry_image(|| fs::rename(&src, &dest))
                    .with_context(|| format!("无法替换 {name}"))?;
            } else {
                // MoveFileW fails if another file appeared since the preflight check.
                unsafe {
                    MoveFileW(
                        &HSTRING::from(src.as_os_str()),
                        &HSTRING::from(dest.as_os_str()),
                    )?
                };
            }
            self.changed.push(name);
        }
        Ok(())
    }

    fn rollback(&mut self, setup: bool) -> Result<()> {
        if let Some(child) = &mut self.candidate {
            if child.try_wait()?.is_none() {
                child.kill()?;
                child.wait()?;
            }
        }
        for &name in self.changed.iter().rev() {
            let staged = self.stage.join(name);
            let live = self.app.join(name);
            if self.installed.contains(&name) {
                fs::copy(self.backup.join(name), &staged)?;
                retry_image(|| fs::rename(&staged, &live))
                    .with_context(|| format!("无法还原 {name}"))?;
            } else {
                retry_image(|| fs::rename(&live, &staged))
                    .with_context(|| format!("无法撤回 {name}"))?;
            }
        }
        if self.candidate.is_some() || (setup && !self.changed.is_empty()) {
            for name in CONFIGS {
                let original = self.backup.join(name);
                let live = self.config.join(name);
                if original.try_exists()? {
                    let restore = self.backup.join(format!("{name}.restore"));
                    fs::copy(original, &restore)?;
                    fs::rename(restore, live)?;
                } else if present(&live)? {
                    fs::rename(live, self.backup.join(format!("{name}.failed")))?;
                }
            }
        }
        drop(launch(self.app, None)?);
        Ok(())
    }
}

fn install() -> Result<()> {
    let pid = env::var("POMDESK_INSTALL_PID")?.parse()?;
    let parent = unsafe {
        Owned::new(OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )?)
    };
    let app = parent_directory(*parent)?;
    let config = PathBuf::from(env::var_os("POMDESK_CONFIG").context("缺少配置目录。")?);
    assert_local_path(&config)?;
    let zip = PathBuf::from(env::var_os("POMDESK_ZIP").context("缺少更新包路径。")?);
    let current = env::var("POMDESK_CURRENT")?;
    let pin = env::var("POMDESK_PIN")?;
    let id = format!("{:032x}", unsafe { CoCreateGuid()? }.to_u128());
    let signal = format!(r"Local\PomDesk.Update.{id}");
    let event = unsafe {
        let event = Owned::new(CreateEventW(None, true, false, &HSTRING::from(&signal))?);
        ensure!(GetLastError() != ERROR_ALREADY_EXISTS, "更新事件已存在。");
        event
    };
    let dir = app.join(format!(".pomdesk-new-{id}"));
    fs::create_dir(&dir)?;
    let stage = Stage(dir);
    let package = prepare(&app, &zip, &current, &pin, &stage.0)?;
    if let Ok(next) = env::var("POMDESK_NEXT") {
        ensure!(next == package.version, "更新版本与确认的版本不符。");
    }
    let installed = installed_files(&app, &current, &package.files)?;
    let updates = config.join("updates");
    fs::create_dir_all(&updates)?;
    assert_local_path(&updates)?;
    // A copy launched by the host from a new backup directory can replace
    // the installed updater. Never overwrite an existing backup.
    let running = env::current_exe()?;
    let backup = if running.parent().and_then(Path::parent) == Some(&updates) {
        assert_local_path(&running)?;
        assert_updater(&running, &current)?;
        let directory = running.parent().context("缺少更新器目录。")?;
        ensure!(
            fs::read_dir(directory)?.count() == 1,
            "更新备份目录已被占用。"
        );
        directory.to_owned()
    } else {
        let path = updates.join(id);
        fs::create_dir(&path)?;
        path
    };
    let status = backup.join("status.txt");
    for name in &installed {
        let destination = backup.join(name);
        if destination != running {
            fs::copy(app.join(name), destination)?;
        }
    }
    fs::write(
        &status,
        format!("等待退出 {current} -> {}", package.version),
    )?;
    io::stdout().write_all(b"READY\n")?;
    io::stdout().flush()?;
    if unsafe { WaitForSingleObject(*parent, 30_000) } != WAIT_OBJECT_0 {
        fs::write(status, "原进程未退出，未安装。")?;
        return Ok(());
    }
    let mut job = Install {
        app: &app,
        config: &config,
        stage: &stage.0,
        backup: &backup,
        installed: &installed,
        changed: Vec::new(),
        candidate: None,
    };
    match job.replace(&package, &current, *event, &signal) {
        Ok(()) => fs::write(status, format!("已更新到 {}", package.version))?,
        Err(error) => {
            if let Err(failure) = job.rollback(package.setup.is_some()) {
                fs::write(
                    status,
                    format!("更新中断。{error:#}。回滚失败。{failure:#}"),
                )?;
                bail!("回滚失败。{failure:#}");
            }
            fs::write(status, format!("已回滚 {error:#}"))?;
        }
    }
    Ok(())
}

pub fn run() -> Result<()> {
    let lock = unsafe {
        Owned::new(CreateMutexW(
            None,
            false,
            w!(r"Local\PomDesk.PackageInstall"),
        )?)
    };
    ensure!(
        matches!(
            unsafe { WaitForSingleObject(*lock, 0) },
            WAIT_OBJECT_0 | WAIT_ABANDONED
        ),
        "已有更新正在进行。"
    );
    let result = install();
    unsafe { ReleaseMutex(*lock)? };
    result
}
