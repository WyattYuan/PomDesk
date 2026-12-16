use std::{os::windows::fs::MetadataExt, path::Path};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

// Standalone labs normally never persist anything. An explicit fixture may
// opt in only inside an existing, private <bin>/lab/<name> directory.
pub(super) fn lab_layout(path: &Path) -> bool {
    let Some(bin) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned))
    else {
        return false;
    };
    let Some(dir) = path.parent() else {
        return false;
    };
    let Some(name) = dir.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let base = bin.join("lab");
    let plain_dir = |p: &Path| {
        p.symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
    };
    name.len() <= 40
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        && path == base.join(name).join("editor-window.json")
        && plain_dir(&base)
        && plain_dir(dir)
        && match path.symlink_metadata() {
            Ok(m) => m.is_file() && m.file_attributes() & 0x400 == 0,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
}

// GPUI's saved placement uses the cached non-client border. After moving
// between monitors that can describe the previous DPI. Persist the measured
// client area instead, preserving the existing [x, y, width, height] DIP file.
pub(super) fn client_bounds(win: &gpui::Window) -> Option<[f32; 4]> {
    let hwnd = super::box_popup::hwnd(win)?;
    let mut origin = POINT::default();
    let mut client = RECT::default();
    // SAFETY: same-thread HWND and local output pointers. Ignore transient
    // minimized and maximized bounds so the last normal placement survives.
    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        GetClientRect(hwnd, &mut client).ok()?;
        ClientToScreen(hwnd, &mut origin).ok().ok()?;
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            return None;
        }
        let data =
            [origin.x, origin.y, client.right, client.bottom].map(|v| v as f32 * 96.0 / dpi as f32);
        (data[2] >= 800. && data[3] >= 560.).then_some(data)
    }
}

pub(super) fn restore(win: &gpui::Window, bounds: gpui::Bounds<gpui::Pixels>) {
    let Some(hwnd) = super::box_popup::hwnd(win) else {
        return;
    };
    // SAFETY: the validated display was selected when opening this window.
    // Measure again after initial placement, once its target DPI is effective.
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 || IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return;
        }
        let px = |v: gpui::Pixels| (f32::from(v) * dpi as f32 / 96.).round() as i32;
        let mut origin = POINT::default();
        let mut client = RECT::default();
        let mut outer = RECT::default();
        if GetClientRect(hwnd, &mut client).is_err()
            || GetWindowRect(hwnd, &mut outer).is_err()
            || !ClientToScreen(hwnd, &mut origin).as_bool()
        {
            return;
        }
        let x = px(bounds.left());
        let y = px(bounds.top());
        let width = px(bounds.size.width);
        let height = px(bounds.size.height);
        if (x, y, width, height) != (origin.x, origin.y, client.right, client.bottom) {
            let _ = SetWindowPos(
                hwnd,
                None,
                x + outer.left - origin.x,
                y + outer.top - origin.y,
                width + outer.right - outer.left - client.right,
                height + outer.bottom - outer.top - client.bottom,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

pub(super) fn install(win: &gpui::Window) {
    if let Some(hwnd) = super::box_popup::hwnd(win) {
        // SAFETY: our main window on its UI thread. Reference data holds no pointers.
        unsafe {
            let _ = SetWindowSubclass(hwnd, Some(on_move), 1, 0);
        }
    }
}

fn scaled(value: u16, from: u32, to: u32) -> i32 {
    ((u32::from(value) * to + from / 2) / from) as i32
}

// Windows scales the outer rect, but GPUI's custom frame is not proportional.
// Keep the client size from the start of the move, including across repeated
// transitions. Let GPUI handle WM_DPICHANGED and update its own scale first.
unsafe extern "system" fn on_move(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: all Win32 calls use this live, subclassed window and stack outputs.
    unsafe {
        match msg {
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(on_move), id);
            }
            WM_ENTERSIZEMOVE => {
                let mut client = RECT::default();
                let dpi = GetDpiForWindow(hwnd);
                if !IsZoomed(hwnd).as_bool()
                    && GetClientRect(hwnd, &mut client).is_ok()
                    && (1..=65535).contains(&client.right)
                    && (1..=65535).contains(&client.bottom)
                    && (48..=960).contains(&dpi)
                {
                    let size = (dpi as usize) << 32
                        | (client.bottom as usize) << 16
                        | client.right as usize;
                    let _ = SetWindowSubclass(hwnd, Some(on_move), id, size);
                }
            }
            WM_SIZING | WM_EXITSIZEMOVE if data != 0 => {
                let _ = SetWindowSubclass(hwnd, Some(on_move), id, 0);
            }
            WM_DPICHANGED if data != 0 => {
                let result = DefSubclassProc(hwnd, msg, w, l);
                let old = (data >> 32) as u32;
                let dpi = GetDpiForWindow(hwnd);
                let mut client = RECT::default();
                let mut outer = RECT::default();
                if (48..=960).contains(&dpi)
                    && !IsZoomed(hwnd).as_bool()
                    && !IsIconic(hwnd).as_bool()
                    && GetClientRect(hwnd, &mut client).is_ok()
                    && GetWindowRect(hwnd, &mut outer).is_ok()
                {
                    let dx = scaled(data as u16, old, dpi) - client.right;
                    let dy = scaled((data >> 16) as u16, old, dpi) - client.bottom;
                    // Do not fight deliberate changes such as snapping to a work area.
                    if (dx != 0 || dy != 0) && dx.abs() <= 32 && dy.abs() <= 32 {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            0,
                            0,
                            outer.right - outer.left + dx,
                            outer.bottom - outer.top + dy,
                            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                return result;
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

#[test]
fn mixed_dpi_client_uses_the_original_move_size() {
    assert_eq!(scaled(2160, 192, 96), 1080);
    assert_eq!(scaled(1444, 192, 96), 722);
    assert_eq!(scaled(1080, 96, 192), 2160);
    assert_eq!(scaled(1081, 96, 144), 1622);
}
