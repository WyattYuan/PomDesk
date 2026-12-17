//! The current user's PATH is system state, never part of imported settings.
use crate::{preferences::CliPath, update_files::Identity};
use anyhow::{ensure, Context, Result};
use std::{io, path::Path};
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::{LPARAM, WPARAM},
        System::Environment::ExpandEnvironmentStringsW,
        UI::WindowsAndMessaging::*,
    },
};
use winreg::{
    enums::{KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ},
    types::ToRegValue,
    RegKey, RegValue, HKCU, HKLM,
};

const ENV: &str = "Environment";
const OWNERS: &str = r"Software\PomDesk\CliPath";
const MACHINE: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
const CLI: &str = "pomdesk-cli.exe";

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Install,
    Enable,
    Disable,
    Uninstall,
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn directory() -> Result<String> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .and_then(Path::to_str)
        .context("无法读取程序目录。")?;
    ensure!(
        !dir.contains([';', '%', '"']),
        "程序目录含有 PATH 特殊字符。"
    );
    Ok(dir.to_owned())
}

fn path_value(root: &RegKey, key: &str) -> Result<Option<RegValue<'static>>> {
    Ok(optional(
        root.open_subkey_with_flags(key, KEY_QUERY_VALUE)
            .and_then(|k| k.get_raw_value("Path")),
    )?)
}

fn decode(value: Option<&RegValue<'_>>) -> Result<String> {
    let Some(value) = value else {
        return Ok(String::new());
    };
    let (pairs, rest) = value.bytes.as_chunks::<2>();
    ensure!(
        matches!(value.vtype, REG_SZ | REG_EXPAND_SZ) && rest.is_empty(),
        "PATH 类型或内容无效。"
    );
    let words: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    let text = String::from_utf16(words.strip_suffix(&[0]).unwrap_or(&words))?;
    ensure!(!text.contains('\0'), "PATH 中含有无效的空字符。");
    Ok(text)
}

fn equivalent(entry: &str, dir: &str, expand: bool) -> bool {
    let expanded;
    let mut value = entry.trim().trim_matches('"');
    if expand && value.contains('%') {
        let mut buffer = vec![0; 32768];
        let size =
            unsafe { ExpandEnvironmentStringsW(&HSTRING::from(value), Some(&mut buffer)) } as usize;
        if size == 0 || size > buffer.len() {
            return false;
        }
        expanded = String::from_utf16_lossy(&buffer[..size - 1]);
        value = &expanded;
    }
    value
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
        == dir.trim_end_matches('\\').to_lowercase()
}

fn owner(root: &RegKey, dir: &str) -> Result<Option<String>> {
    Ok(optional(
        root.open_subkey_with_flags(OWNERS, KEY_QUERY_VALUE)
            .and_then(|key| key.get_value(dir)),
    )?)
}

fn state(path: &str, expand: bool, dir: &str, marker: Option<&str>) -> CliPath {
    let mut matches = path
        .split(';')
        .filter(|entry| equivalent(entry, dir, expand));
    match (matches.next(), matches.next()) {
        (None, _) => CliPath::Off,
        (Some(entry), None)
            if entry == dir && matches!(marker, Some("added" | "missing" | "trailing")) =>
        {
            CliPath::On
        }
        _ => CliPath::External,
    }
}

fn machine_has(dir: &str) -> Result<bool> {
    let machine = path_value(HKLM, MACHINE)?;
    Ok(decode(machine.as_ref())?
        .split(';')
        .any(|s| equivalent(s, dir, true)))
}

fn changes(root: &RegKey, dir: &str, action: Action) -> Result<bool> {
    let old = path_value(root, ENV)?;
    let path = decode(old.as_ref())?;
    let expand = old.as_ref().is_none_or(|v| v.vtype == REG_EXPAND_SZ);
    let marker = owner(root, dir)?;
    let current = state(&path, expand, dir, marker.as_deref());
    let (new_path, new_owner) = match action {
        Action::Enable | Action::Install => {
            // Do not reclaim a user-managed entry or undo an explicit opt-out on upgrade.
            if current != CliPath::Off || (action == Action::Install && marker.is_some()) {
                return Ok(false);
            }
            let mode = if old.is_none() {
                "missing"
            } else if path.ends_with(';') {
                "trailing"
            } else {
                "added"
            };
            let separator = if path.is_empty() || path.ends_with(';') {
                ""
            } else {
                ";"
            };
            (format!("{path}{separator}{dir}"), Some(mode))
        }
        Action::Disable | Action::Uninstall => {
            if current != CliPath::On {
                if action == Action::Uninstall && marker.is_some() {
                    root.open_subkey_with_flags(OWNERS, KEY_SET_VALUE)?
                        .delete_value(dir)?;
                }
                return Ok(false);
            }
            let mut text = path
                .split(';')
                .filter(|s| *s != dir)
                .collect::<Vec<_>>()
                .join(";");
            if marker.as_deref() == Some("trailing") && path.ends_with(dir) {
                text.push(';');
            }
            (text, (action == Action::Disable).then_some("off"))
        }
    };
    ensure!(new_path.encode_utf16().count() < 32767, "用户 PATH 过长。");
    let access = KEY_SET_VALUE | KEY_QUERY_VALUE;
    let env = root.create_subkey_with_flags(ENV, access)?.0;
    let owners = root.create_subkey_with_flags(OWNERS, access)?.0;
    ensure!(
        optional(env.get_raw_value("Path"))? == old,
        "PATH 已变化，请重试。"
    );
    let save_owner = |value: Option<&str>| match value {
        Some(s) => owners.set_value(dir, &s),
        None => owners.delete_value(dir),
    };
    save_owner(new_owner)?;
    let write = if new_path.is_empty() && marker.as_deref() == Some("missing") {
        env.delete_value("Path")
    } else {
        let mut value = new_path.to_reg_value();
        if expand {
            value.vtype = REG_EXPAND_SZ;
        }
        env.set_raw_value("Path", &value)
    };
    if let Err(err) = write {
        save_owner(marker.as_deref())?;
        return Err(err.into());
    }
    Ok(true)
}

fn notify() {
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(w!("Environment").as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            None,
        );
    }
}

pub fn status() -> CliPath {
    let read = || -> Result<CliPath> {
        let dir = directory()?;
        let old = path_value(HKCU, ENV)?;
        let state = state(
            &decode(old.as_ref())?,
            old.is_some_and(|v| v.vtype == REG_EXPAND_SZ),
            &dir,
            owner(HKCU, &dir)?.as_deref(),
        );
        if state == CliPath::Off && machine_has(&dir)? {
            return Ok(CliPath::External);
        }
        Ok(state)
    };
    read().unwrap_or_default()
}

fn apply(action: Action) -> Result<bool> {
    let dir = directory()?;
    if matches!(action, Action::Install | Action::Enable) {
        if machine_has(&dir)? {
            return Ok(false);
        }
        let file = Path::new(&dir).join(CLI);
        ensure!(
            Identity::read(&file).is_ok_and(|v| v.matches(CLI, env!("CARGO_PKG_VERSION"))),
            "找不到与 PomDesk 版本匹配的 pomdesk-cli.exe。"
        );
    }
    changes(HKCU, &dir, action)
}

pub fn set(enabled: bool) -> Result<()> {
    if apply(if enabled {
        Action::Enable
    } else {
        Action::Disable
    })? {
        // A broadcast can wait on other applications. Never block the desktop window.
        let _ = std::thread::Builder::new().spawn(notify);
    }
    Ok(())
}

pub fn setup(command: &str) -> Result<()> {
    let action = match command {
        "--install-cli-path" => Action::Install,
        "--uninstall-cli-path" => Action::Uninstall,
        "--enable-cli-path" => Action::Enable,
        "--disable-cli-path" => Action::Disable,
        _ => anyhow::bail!("无效的 PATH 操作。"),
    };
    if apply(action)? {
        notify();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = r"C:\Test 用户\PomDesk";

    // Use only a disposable HKCU subtree. Never change the process or user PATH.
    #[test]
    fn setup_toggle_upgrade_and_uninstall_preserve_user_entries() -> Result<()> {
        let name = format!(r"Software\PomDeskPathTest-{}", std::process::id());
        let (root, disposition) = HKCU.create_subkey(&name)?;
        assert_eq!(disposition, winreg::enums::REG_CREATED_NEW_KEY);
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = HKCU.delete_subkey_all(&self.0);
            }
        }
        let _cleanup = Cleanup(name);
        let env = root.create_subkey(ENV)?.0;
        let read = || path_value(&root, ENV);
        for action in [Action::Install, Action::Enable] {
            assert!(changes(&root, DIR, action)?);
            let value = read()?.unwrap();
            assert_eq!(value.vtype, REG_EXPAND_SZ);
            assert_eq!(decode(Some(&value))?, DIR);
            assert!(!changes(&root, DIR, Action::Install)?);
            assert!(changes(&root, DIR, Action::Disable)?);
            assert!(read()?.is_none());
            assert!(!changes(&root, DIR, Action::Install)?);
        }
        assert!(!changes(&root, DIR, Action::Uninstall)?);
        assert!(owner(&root, DIR)?.is_none());
        for kind in [REG_EXPAND_SZ, REG_SZ] {
            for text in [
                "",
                r"%USERPROFILE%\bin;D:\Apps",
                r"D:\Apps;",
                r"C:\ABC;;D:\xyz",
            ] {
                let mut initial = text.to_reg_value();
                initial.vtype = kind.clone();
                env.set_raw_value("Path", &initial)?;
                assert!(changes(&root, DIR, Action::Install)?);
                assert_eq!(read()?.unwrap().vtype, kind);
                assert!(!changes(&root, DIR, Action::Enable)?);
                assert!(changes(&root, DIR, Action::Uninstall)?);
                assert_eq!(read()?.unwrap(), initial);
            }
        }
        env.set_value("Path", &r"C:\tools")?;
        changes(&root, DIR, Action::Install)?;
        env.set_value("Path", &format!(r"C:\tools;{DIR};D:\new"))?;
        changes(&root, DIR, Action::Uninstall)?;
        assert_eq!(decode(read()?.as_ref())?, r"C:\tools;D:\new");
        for foreign in [DIR, r#""c:\test 用户\pomdesk\""#] {
            env.set_value("Path", &foreign)?;
            assert!(!changes(&root, DIR, Action::Install)?);
            assert!(!changes(&root, DIR, Action::Uninstall)?);
            assert_eq!(decode(read()?.as_ref())?, foreign);
        }
        env.set_value("Path", &42_u32)?;
        assert!(changes(&root, DIR, Action::Install).is_err());
        assert_eq!(env.get_value::<u32, _>("Path")?, 42);
        Ok(())
    }

    #[test]
    fn external_paths_cannot_be_claimed_or_removed() {
        assert_eq!(state(DIR, true, DIR, None), CliPath::External);
        assert_eq!(state(DIR, true, DIR, Some("added")), CliPath::On);
        assert_eq!(
            state(&format!("{DIR};{DIR}"), true, DIR, Some("added")),
            CliPath::External
        );
        assert_eq!(state(&format!("{DIR}2"), true, DIR, None), CliPath::Off);
        let dir = std::env::var("SystemRoot").unwrap();
        assert_eq!(state("%SystemRoot%", true, &dir, None), CliPath::External);
        assert_eq!(state("%SystemRoot%", false, &dir, None), CliPath::Off);
    }
}
