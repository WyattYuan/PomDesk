//! Per-user static verbs for the desktop background only.
use crate::{host, ui::Action};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};
use winreg::{
    enums::{KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_CREATED_NEW_KEY},
    types::ToRegValue,
    RegKey, HKCU,
};

const KEY: &str = r"Software\Classes\DesktopBackground\shell\PomDesk";
const OWNER: &str = "PomDesk.MenuVersion";
const FORMAT: &str = "PomDesk.DesktopBackground.1";
const VERBS: [(&str, &str, Action); 3] = [
    ("--arrange-desktop", "整理桌面", Action::ArrangeDesktop),
    ("--collect-desktop", "收纳桌面文件", Action::CollectDesktop),
    ("--settings", "设置中心", Action::Settings),
];

pub fn command(arg: &str) -> Option<usize> {
    VERBS.iter().position(|v| v.0 == arg)
}

pub fn action(id: usize) -> Option<Action> {
    VERBS.get(id).map(|v| v.2)
}

pub unsafe fn forward(title: &HSTRING, id: usize) -> Result<()> {
    // A concurrent first launch may own the mutex before creating its control window.
    for _ in 0..60 {
        if let Ok(hwnd) = FindWindowW(host::CONTROL, title) {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != 0 {
                let _ = AllowSetForegroundWindow(pid);
            }
            return PostMessageW(Some(hwnd), host::DESKTOP_COMMAND, WPARAM(id), LPARAM(0));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Err(Error::new(E_FAIL, "PomDesk 正在启动或退出，请稍后重试。"))
}

fn matches_value(key: &RegKey, name: &str, expected: &str) -> bool {
    // Only an exact REG_SZ is ours. Other registry string types may decode to the same text.
    key.get_raw_value(name)
        .is_ok_and(|value| value == expected.to_reg_value())
}

fn install(key: &RegKey, refresh: bool) -> Result<bool> {
    let path = std::env::current_exe()?;
    let exe = path
        .to_str()
        .ok_or_else(|| Error::new(E_FAIL, "程序路径包含无效字符。"))?;
    let icon = format!(r#""{exe}",0"#);
    if refresh && matches_value(key, "Icon", &icon) {
        return Ok(false);
    }
    key.set_value(OWNER, &FORMAT)?;
    key.set_value("MUIVerb", &"PomDesk")?;
    key.set_value("SubCommands", &"")?;
    for (i, (arg, label, _)) in VERBS.iter().enumerate() {
        let sub = format!(r"shell\{i:02}");
        key.create_subkey_with_flags(&sub, KEY_SET_VALUE)?
            .0
            .set_value("MUIVerb", label)?;
        key.create_subkey_with_flags(format!(r"{sub}\command"), KEY_SET_VALUE)?
            .0
            .set_value("", &format!(r#""{exe}" {arg}"#))?;
    }
    // Update this last. A failed path migration should retry on next startup.
    key.set_value("Icon", &icon)?;
    Ok(true)
}

pub enum Registration {
    Enable,
    Disable,
    Refresh,
}

pub unsafe fn configure(mode: Registration) -> Result<()> {
    let access = KEY_READ | KEY_WRITE;
    let (key, created) = if matches!(mode, Registration::Enable) {
        let (key, disposition) = HKCU.create_subkey_with_flags(KEY, access)?;
        (key, disposition == REG_CREATED_NEW_KEY)
    } else {
        match HKCU.open_subkey_with_flags(KEY, access) {
            Ok(key) => (key, false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    };
    if !created && !matches_value(&key, OWNER, FORMAT) {
        if matches!(mode, Registration::Refresh) {
            return Ok(());
        }
        return Err(Error::new(E_FAIL, "桌面已有同名菜单，已保留原项。"));
    }
    if matches!(mode, Registration::Disable) {
        drop(key);
        HKCU.delete_subkey_all(KEY)?;
    } else {
        match install(&key, matches!(mode, Registration::Refresh)) {
            Ok(false) => return Ok(()),
            Ok(true) => {}
            Err(e) => {
                if created {
                    drop(key);
                    let _ = HKCU.delete_subkey_all(KEY);
                }
                return Err(e);
            }
        }
    }
    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    Ok(())
}
