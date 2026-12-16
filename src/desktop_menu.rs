//! Per-user static verbs for the desktop background only.
use crate::{host, ui::Action};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        System::Registry::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

const KEY: PCWSTR = w!(r"Software\Classes\DesktopBackground\shell\PomDesk");
const OWNER: PCWSTR = w!("PomDesk.MenuVersion");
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

unsafe fn read(key: HKEY, name: PCWSTR) -> Option<String> {
    let mut data = [0u16; 1024];
    let mut size = size_of_val(&data) as u32;
    RegGetValueW(
        key,
        PCWSTR::null(),
        name,
        RRF_RT_REG_SZ,
        None,
        Some(data.as_mut_ptr().cast()),
        Some(&mut size),
    )
    .ok()
    .ok()?;
    String::from_utf16(&data[..(size as usize / 2).checked_sub(1)?]).ok()
}

unsafe fn write(key: HKEY, subkey: &str, name: PCWSTR, value: &str) -> Result<()> {
    let data = value.encode_utf16().chain([0]).collect::<Vec<_>>();
    RegSetKeyValueW(
        key,
        &HSTRING::from(subkey),
        name,
        REG_SZ.0,
        Some(data.as_ptr().cast()),
        (data.len() * 2) as u32,
    )
    .ok()
}

unsafe fn install(key: HKEY, exe: &str) -> Result<()> {
    write(key, "", OWNER, FORMAT)?;
    write(key, "", w!("MUIVerb"), "PomDesk")?;
    write(key, "", w!("SubCommands"), "")?;
    for (i, (arg, label, _)) in VERBS.iter().enumerate() {
        let sub = format!(r"shell\{i:02}");
        write(key, &sub, w!("MUIVerb"), label)?;
        write(
            key,
            &format!(r"{sub}\command"),
            PCWSTR::null(),
            &format!(r#""{exe}" {arg}"#),
        )?;
    }
    // Update this last. A failed path migration should retry on next startup.
    write(key, "", w!("Icon"), &format!(r#""{exe}",0"#))
}

pub enum Registration {
    Enable,
    Disable,
    Refresh,
}

pub unsafe fn configure(mode: Registration) -> Result<()> {
    let mut raw = HKEY::default();
    let mut created = false;
    if matches!(mode, Registration::Enable) {
        let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            KEY,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut raw,
            Some(&mut disposition),
        )
        .ok()?;
        created = disposition == REG_CREATED_NEW_KEY;
    } else {
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, KEY, None, KEY_READ | KEY_WRITE, &mut raw);
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        status.ok()?;
    }
    let key = Owned::new(raw);
    if !created && read(*key, OWNER).as_deref() != Some(FORMAT) {
        if matches!(mode, Registration::Refresh) {
            return Ok(());
        }
        return Err(Error::new(E_FAIL, "桌面已有同名菜单，已保留原项。"));
    }
    if matches!(mode, Registration::Disable) {
        drop(key);
        RegDeleteTreeW(HKEY_CURRENT_USER, KEY).ok()?;
    } else {
        let path = std::env::current_exe().map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        let exe = path
            .to_str()
            .ok_or_else(|| Error::new(E_FAIL, "程序路径包含无效字符。"))?;
        if matches!(mode, Registration::Refresh)
            && read(*key, w!("Icon")) == Some(format!(r#""{exe}",0"#))
        {
            return Ok(());
        }
        if let Err(e) = install(*key, exe) {
            if created {
                drop(key);
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, KEY);
            }
            return Err(e);
        }
    }
    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    Ok(())
}
