//! send_drop <hwnd_decimal> <client_x_px> <client_y_px> <absolute_fixture_path> <move|copy|link>
//! Checks the OLE handoff, not the asynchronous file result. The caller supplies
//! a generated fixture and verifies the source and target in the lab profile.
use std::{cell::Cell, env, error::Error, path::PathBuf, time::Instant};
use windows::{
    core::{implement, BOOL, HRESULT, HSTRING},
    Win32::{
        Foundation::{
            DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND, LPARAM, POINT,
            S_OK, WPARAM,
        },
        Graphics::Gdi::ClientToScreen,
        System::{
            Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
            DataExchange::RegisterClipboardFormatW,
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{
                DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize, OleUninitialize,
                ReleaseStgMedium, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE,
                DROPEFFECT_NONE,
            },
            SystemServices::{MK_CONTROL, MK_LBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS},
            Threading::GetCurrentThreadId,
        },
        UI::{
            HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            Input::KeyboardAndMouse::{
                GetKeyboardState, SetKeyboardState, VK_CONTROL, VK_LBUTTON, VK_MENU, VK_RBUTTON,
                VK_SHIFT,
            },
            Shell::{
                BHID_DataObject, IShellItem, SHCreateItemFromParsingName, CFSTR_PERFORMEDDROPEFFECT,
            },
            WindowsAndMessaging::{
                GetClassNameW, GetCursorPos, GetGUIThreadInfo, GetWindowThreadProcessId, IsChild,
                PostMessageW, SetCursorPos, WindowFromPoint, GUITHREADINFO, WM_LBUTTONUP,
                WM_MOUSEMOVE,
            },
        },
    },
};

fn hits(hwnd: HWND, point: POINT) -> bool {
    unsafe {
        let mut name = [0; 256];
        let n = GetClassNameW(hwnd, &mut name) as usize;
        let hit = WindowFromPoint(point);
        name[..n].iter().copied().eq("PomDesk.Box.1".encode_utf16())
            && (hit == hwnd || IsChild(hwnd, hit).as_bool())
            && GetWindowThreadProcessId(hwnd, None) == GetWindowThreadProcessId(hit, None)
    }
}

fn name(effect: DROPEFFECT) -> &'static str {
    match effect {
        DROPEFFECT_MOVE => "move",
        DROPEFFECT_COPY => "copy",
        DROPEFFECT_LINK => "link",
        DROPEFFECT_NONE => "none",
        _ => "unknown",
    }
}

fn mode(arg: &str) -> Option<(DROPEFFECT, MODIFIERKEYS_FLAGS)> {
    match arg {
        "move" | "move-only" => Some((DROPEFFECT_MOVE, MK_SHIFT)),
        "copy" => Some((DROPEFFECT_COPY, MK_CONTROL)),
        "link" => Some((DROPEFFECT_LINK, MK_CONTROL | MK_SHIFT)),
        _ => None,
    }
}

unsafe fn performed(data: &IDataObject) -> Option<DROPEFFECT> {
    let fmt = FORMATETC {
        cfFormat: RegisterClipboardFormatW(CFSTR_PERFORMEDDROPEFFECT) as u16,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    let mut medium = data.GetData(&fmt).ok()?;
    let mut value = None;
    if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        let mem = medium.u.hGlobal;
        if GlobalSize(mem) >= size_of::<u32>() {
            let ptr = GlobalLock(mem).cast::<u32>();
            if !ptr.is_null() {
                value = Some(DROPEFFECT(ptr.read_unaligned()));
                let _ = GlobalUnlock(mem);
            }
        }
    }
    ReleaseStgMedium(&mut medium);
    value
}

#[implement(IDropSource)]
struct Source {
    hwnd: HWND,
    point: POINT,
    started: Instant,
    expected: DROPEFFECT,
    feedback: Cell<Option<DROPEFFECT>>,
}

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, flags: MODIFIERKEYS_FLAGS) -> HRESULT {
        let mut p = POINT::default();
        if escape.as_bool()
            || self.started.elapsed().as_millis() >= 1000
            || unsafe { GetCursorPos(&mut p) }.is_err()
            || p != self.point
            || !hits(self.hwnd, p)
        {
            return DRAGDROP_S_CANCEL;
        }
        match self.feedback.get() {
            Some(actual) if actual == self.expected => {
                println!("stage=release hover={} keys={}", name(actual), flags.0);
                DRAGDROP_S_DROP
            }
            None | Some(DROPEFFECT_NONE) => S_OK,
            Some(_) => DRAGDROP_S_CANCEL,
        }
    }

    fn GiveFeedback(&self, effect: DROPEFFECT) -> HRESULT {
        if self.feedback.replace(Some(effect)) != Some(effect) {
            println!("stage=hover effect={} raw={}", name(effect), effect.0);
        }

        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

unsafe fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    const USAGE: &str = "usage: send_drop <hwnd_decimal> <client_x_px> <client_y_px> <fixture_absolute_path> [move|copy|link]";
    if !(4..=5).contains(&args.len()) {
        return Err(USAGE.into());
    }
    let (allowed, modifiers) =
        mode(args.get(4).map_or("link", |s| s.to_str().unwrap_or(""))).ok_or(USAGE)?;
    let hwnd = HWND(args[0].to_string_lossy().parse::<usize>()? as _);
    let mut point = POINT {
        x: args[1].to_string_lossy().parse()?,
        y: args[2].to_string_lossy().parse()?,
    };
    let path = PathBuf::from(&args[3]);
    if !path.is_absolute() || !path.exists() {
        return Err("expected an existing absolute fixture path".into());
    }

    let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
    let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
    let expected = if allowed == DROPEFFECT_MOVE {
        DROPEFFECT_NONE
    } else {
        allowed
    };
    ClientToScreen(hwnd, &mut point).ok()?;
    let POINT { x, y } = point;
    if !hits(hwnd, point) {
        return Err("drop point does not hit the specified PomDesk.Box.1 window".into());
    }
    let source: IDropSource = Source {
        hwnd,
        point,
        started: Instant::now(),
        expected: allowed,
        feedback: Cell::new(None),
    }
    .into();
    let mut before = POINT::default();
    GetCursorPos(&mut before)?;
    let mut original = [0; 256];
    GetKeyboardState(&mut original)?;
    if [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LBUTTON, VK_RBUTTON]
        .iter()
        .any(|key| original[key.0 as usize] & 0x80 != 0)
    {
        return Err("mouse or modifier already pressed".into());
    }
    println!(
        "stage=enter allowed={} screen_x={x} screen_y={y}",
        name(allowed)
    );
    // SetKeyboardState is scoped to this sender's private input queue.
    // Never synthesize machine-wide keyboard or mouse button input.
    let mut local = original;
    if modifiers.contains(MK_SHIFT) {
        local[VK_SHIFT.0 as usize] |= 0x80;
    }
    if modifiers.contains(MK_CONTROL) {
        local[VK_CONTROL.0 as usize] |= 0x80;
    }
    SetKeyboardState(&local)?;
    if let Err(error) = SetCursorPos(x, y) {
        let _ = SetKeyboardState(&original);
        return Err(error.into());
    }
    let mut effect = DROPEFFECT_NONE;
    let id = GetCurrentThreadId();
    let (stop, wait) = std::sync::mpsc::channel::<()>();
    let wake = std::thread::spawn(move || {
        for i in 0..25 {
            if wait
                .recv_timeout(std::time::Duration::from_millis(48))
                .is_ok()
            {
                return;
            }
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let valid = GetGUIThreadInfo(id, &mut info).is_ok();
            let cap = info.hwndCapture;
            let own = valid && !cap.is_invalid() && GetWindowThreadProcessId(cap, None) == id;
            let (msg, keys) = if i % 2 == 0 {
                (WM_MOUSEMOVE, modifiers | MK_LBUTTON)
            } else {
                (WM_LBUTTONUP, modifiers)
            };
            let pos = LPARAM(((x as u16 as i32) | (y << 16)) as isize);
            if own {
                let _ = PostMessageW(Some(cap), msg, WPARAM(keys.0 as usize), pos);
            }
        }
    });

    let hr = DoDragDrop(&data, &source, allowed, &mut effect);
    let _ = stop.send(());
    let _ = wake.join();
    let restored = SetKeyboardState(&original);

    let mut now = POINT::default();
    GetCursorPos(&mut now)?;
    if now == point {
        SetCursorPos(before.x, before.y)?;
    }
    restored?;
    let performed = performed(&data);
    println!(
        "stage=finish hr=0x{:08X} allowed={} effect={} result={} performed={}",
        hr.0,
        allowed.0,
        effect.0,
        name(effect),
        performed.map(name).unwrap_or("absent")
    );
    if hr != DRAGDROP_S_DROP
        || effect != expected
        || (allowed == DROPEFFECT_MOVE && performed != Some(DROPEFFECT_NONE))
        || performed == Some(DROPEFFECT_MOVE)
    {
        return Err("unexpected drop result".into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        OleInitialize(None)?;
        let result = run();
        OleUninitialize();
        result
    }
}
