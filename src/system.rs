use std::{
    ffi::OsString,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::Path,
};
use windows::{
    core::{w, Error, BOOL, HSTRING, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
            FILE_ATTRIBUTE_REPARSE_POINT,
        },
        System::{Registry::*, Threading::GetCurrentProcessId},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

mod above;
pub use above::{show, Above};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("PomDesk");
pub const HOTKEY: usize = 0x5044;

fn command(path: &Path) -> io::Result<Vec<u16>> {
    let mut line = vec![b'"' as u16];
    line.extend(path.as_os_str().encode_wide());
    line.push(b'"' as u16);
    if line.len() > 260 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "登录启动命令超过 260 个字符",
        ));
    }
    line.push(0);
    Ok(line)
}

fn occupied() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "无法确认同名登录启动项属于此版本或相邻目录中的 PomDesk 旧版，已保留原项。",
    )
}

fn run_value() -> io::Result<Option<Vec<u16>>> {
    let mut data = [0u16; 261];
    let mut size = size_of_val(&data) as u32;
    let mut kind = REG_VALUE_TYPE::default();
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_ANY | RRF_NOEXPAND,
            Some(&mut kind),
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => return Ok(None),
        ERROR_SUCCESS | ERROR_MORE_DATA => {}
        err => return Err(io::Error::from_raw_os_error(err.0 as i32)),
    }
    if status != ERROR_SUCCESS || kind != REG_SZ || !size.is_multiple_of(2) {
        return Err(occupied());
    }
    Ok(Some(data[..size as usize / 2].to_vec()))
}

// Resource values shipped in the portable packages. These builds omitted
// CompanyName. Reject a namesake with a different publisher or version.
fn old_package(path: &Path, version: &str) -> bool {
    for part in path.ancestors().take(2) {
        if !part
            .symlink_metadata()
            .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
        {
            return false;
        }
    }
    let path = HSTRING::from(path.as_os_str());
    let size = unsafe { GetFileVersionInfoSizeW(&path, None) };
    if size == 0 || size > 1024 * 1024 {
        return false;
    }
    let mut info = vec![0u32; (size as usize).div_ceil(4)];
    if unsafe { GetFileVersionInfoW(&path, None, size, info.as_mut_ptr().cast()) }.is_err() {
        return false;
    }
    let matches = |field: &str, expected: &str| {
        let key = HSTRING::from(format!(r"\StringFileInfo\040904b0\{field}"));
        let mut value = std::ptr::null_mut();
        let mut length = 0;
        if !unsafe { VerQueryValueW(info.as_ptr().cast(), &key, &mut value, &mut length) }.as_bool()
        {
            return expected.is_empty();
        }
        // VerQueryValueW returns a pointer into info and a UTF-16 character count.
        let Some(start) = value.addr().checked_sub(info.as_ptr().addr()) else {
            return false;
        };
        if !start.is_multiple_of(2)
            || start > size as usize
            || length as usize > (size as usize - start) / 2
        {
            return false;
        }
        let text = unsafe { std::slice::from_raw_parts(value.cast::<u16>(), length as usize) };
        text.iter().copied().eq(expected.encode_utf16().chain([0]))
    };
    matches("ProductName", "PomDesk")
        && matches("FileDescription", "PomDesk Desktop Organizer")
        && matches("CompanyName", "")
        && matches("InternalName", "PomDesk")
        && matches("OriginalFilename", "PomDesk.exe")
        && matches("FileVersion", version)
        && matches("ProductVersion", version)
}

#[derive(Debug, PartialEq, Eq)]
enum Startup {
    Disabled,
    Current,
    Previous,
}

fn identify_startup(
    exe: &Path,
    line: Option<&[u16]>,
    verify: impl Fn(&Path, &str) -> bool,
) -> io::Result<Startup> {
    let Some(line) = line else {
        return Ok(Startup::Disabled);
    };
    const QUOTE: u16 = b'"' as u16;
    let [QUOTE, raw @ .., QUOTE, 0] = line else {
        return Err(occupied());
    };
    let registered = OsString::from_wide(raw);
    if registered.eq_ignore_ascii_case(exe.as_os_str()) {
        return Ok(Startup::Current);
    }
    let release = exe.parent().and_then(Path::parent).ok_or_else(occupied)?;
    let current = concat!(
        "v",
        env!("CARGO_PKG_VERSION_MAJOR"),
        ".",
        env!("CARGO_PKG_VERSION_MINOR")
    );
    if !release
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("release"))
        || !exe
            .as_os_str()
            .eq_ignore_ascii_case(release.join(current).join("PomDesk.exe").as_os_str())
    {
        return Err(occupied());
    }
    for (directory, version) in [
        ("v0.2", "0.2.1"),
        ("v0.3", "0.3.0"),
        ("v0.4", "0.4.0"),
        ("v0.5", "0.5.0"),
        ("v0.5.1", "0.5.1"),
        ("v0.5.2", "0.5.2"),
        ("v0.6", "0.6.0"),
    ] {
        let old = release.join(directory).join("PomDesk.exe");
        if registered.eq_ignore_ascii_case(old.as_os_str()) && verify(&old, version) {
            return Ok(Startup::Previous);
        }
    }
    Err(occupied())
}

fn startup() -> io::Result<Startup> {
    identify_startup(
        &std::env::current_exe()?,
        run_value()?.as_deref(),
        old_package,
    )
}

pub fn startup_enabled() -> bool {
    matches!(startup(), Ok(Startup::Current | Startup::Previous))
}

pub fn needs_startup_migration() -> bool {
    matches!(startup(), Ok(Startup::Previous))
}

fn replace_startup(expected: Option<&[u16]>, next: Option<&[u16]>) -> io::Result<()> {
    if expected == next {
        return Ok(());
    }
    if run_value()?.as_deref() != expected {
        return Err(io::Error::other("登录启动项已被修改，请重新打开设置。"));
    }
    let status = unsafe {
        if let Some(line) = next {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ.0,
                Some(line.as_ptr().cast()),
                size_of_val(line) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME)
        }
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status.0 as i32));
    }
    Ok(())
}

pub struct StartupChange {
    previous: Option<Vec<u16>>,
    applied: Option<Vec<u16>>,
}

impl StartupChange {
    pub fn rollback(self) -> io::Result<()> {
        replace_startup(self.applied.as_deref(), self.previous.as_deref())
    }
}

pub fn set_startup(enable: bool) -> io::Result<StartupChange> {
    let exe = std::env::current_exe()?;
    let previous = run_value()?;
    let state = identify_startup(&exe, previous.as_deref(), old_package)?;
    let applied = match (enable, state) {
        (true, Startup::Current) => previous.clone(),
        (true, _) => Some(command(&exe)?),
        (false, _) => None,
    };
    replace_startup(previous.as_deref(), applied.as_deref())?;
    Ok(StartupChange { previous, applied })
}

fn binding(shortcut: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let text = shortcut.to_ascii_uppercase();
    let mut parts = text.split('+').map(str::trim);
    let key = parts.next_back()?;
    let vk = match key.as_bytes() {
        [ch] if ch.is_ascii_alphanumeric() => u32::from(*ch),
        [b'F', b'1'..=b'9', ..] => {
            let n = key[1..].parse::<u32>().ok().filter(|n| *n <= 24)?;
            u32::from(VK_F1.0) + n - 1
        }
        _ => return None,
    };
    let mut mods = MOD_NOREPEAT;
    for part in parts {
        let flag = match part {
            "CTRL" => MOD_CONTROL,
            "ALT" => MOD_ALT,
            "SHIFT" => MOD_SHIFT,
            "WIN" => MOD_WIN,
            _ => return None,
        };
        if mods.contains(flag) {
            return None;
        }
        mods |= flag;
    }
    (mods != MOD_NOREPEAT).then_some((mods, vk))
}

pub unsafe fn set_hotkey(h: HWND, shortcut: Option<&str>) -> windows::core::Result<()> {
    if let Some(text) = shortcut {
        let (mods, vk) =
            binding(text).ok_or_else(|| Error::new(E_INVALIDARG, "快捷键格式无效。"))?;
        return RegisterHotKey(Some(h), HOTKEY as i32, mods, vk);
    }
    match UnregisterHotKey(Some(h), HOTKEY as i32) {
        Err(e) if e.code() == ERROR_HOTKEY_NOT_REGISTERED.to_hresult() => Ok(()),
        result => result,
    }
}

pub fn reduced_motion() -> bool {
    let mut enabled = BOOL(1);
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut BOOL).cast()),
            Default::default(),
        )
        .is_ok()
            && !enabled.as_bool()
    }
}

pub fn dark() -> bool {
    let mut light = 1u32;
    let mut size = size_of_val(&light) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut light as *mut u32).cast()),
            Some(&mut size),
        ) == ERROR_SUCCESS
            && light == 0
    }
}

pub fn fullscreen() -> bool {
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        if window.is_invalid()
            || window == GetShellWindow()
            || window == GetDesktopWindow()
            || GetWindowThreadProcessId(window, Some(&mut pid)) == 0
            || pid == GetCurrentProcessId()
            || !IsWindowVisible(window).as_bool()
            || IsIconic(window).as_bool()
        {
            return false;
        }
        let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
        if style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT).0 != 0 {
            return false;
        }
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut client = RECT::default();
        let mut origin = POINT::default();
        if !GetMonitorInfoW(monitor, &mut info).as_bool()
            || GetClientRect(window, &mut client).is_err()
            || !ClientToScreen(window, &mut origin).as_bool()
        {
            return false;
        }
        let full = info.rcMonitor;
        if origin.x > full.left
            || origin.y > full.top
            || origin.x + client.right < full.right
            || origin.y + client.bottom < full.bottom
        {
            return false;
        }
        let mut class = [0u16; 128];
        let n = GetClassNameW(window, &mut class);
        !matches!(
            String::from_utf16_lossy(&class[..n as usize]).as_str(),
            "" | "Progman"
                | "WorkerW"
                | "SHELLDLL_DefView"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_migration_requires_a_verified_sibling_and_no_arguments() {
        let release = Path::new(r"D:\示例 目录\PomDesk\release");
        let exe = release.join(format!(
            r"v{}.{}\PomDesk.exe",
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR")
        ));
        let old = release.join(r"v0.6\PomDesk.exe");
        let verify = |path: &Path, version: &str| path == old && version == "0.6.0";
        let current = command(&exe).unwrap();
        let previous = command(&old).unwrap();
        let read = |line: &[u16]| identify_startup(&exe, Some(line), verify);
        assert_eq!(
            identify_startup(&exe, None, verify).unwrap(),
            Startup::Disabled
        );
        assert_eq!(read(&current).unwrap(), Startup::Current);
        assert_eq!(read(&previous).unwrap(), Startup::Previous);
        assert!(identify_startup(&exe, Some(&previous), |_, _| false).is_err());
        for line in [
            format!(r#""{}" --lab test"#, old.display()),
            format!(r#""{}" --quit"#, exe.display()),
            format!(r#""{}"{}hidden"#, old.display(), '\0'),
            old.display().to_string(),
            r#""D:\其他目录\release\v0.6\PomDesk.exe""#.into(),
            r#""D:\示例 目录\PomDesk\release\v0.6\..\v0.6\PomDesk.exe""#.into(),
            r#""D:\示例 目录\PomDesk\release\v0.6\other.exe""#.into(),
            r#""D:\示例 目录\PomDesk\release\v9.0\PomDesk.exe""#.into(),
        ] {
            let raw: Vec<_> = line.encode_utf16().chain([0]).collect();
            assert_eq!(
                identify_startup(&exe, Some(&raw), |_, _| true)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AlreadyExists,
            );
        }
    }

    #[test]
    fn custom_hotkeys_require_one_key_and_distinct_modifiers() {
        assert_eq!(
            binding("Ctrl+Alt+P"),
            Some((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_P.0.into()))
        );
        assert_eq!(
            binding("win + Shift + 9"),
            Some((MOD_WIN | MOD_SHIFT | MOD_NOREPEAT, b'9'.into()))
        );
        for n in 1..=24 {
            assert_eq!(
                binding(&format!("Alt+F{n}")),
                Some((MOD_ALT | MOD_NOREPEAT, u32::from(VK_F1.0) + n - 1))
            );
        }
        for key in [
            "",
            "P",
            "F1",
            "Ctrl",
            "Ctrl+Shift",
            "Alt+P+Q",
            "Ctrl+Ctrl+A",
            "Win+F0",
            "Win+F25",
            "Alt+F01",
            "Ctrl++X",
            "Ctrl+中",
        ] {
            assert_eq!(binding(key), None);
        }
    }
}
