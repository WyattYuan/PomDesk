use crate::geometry::Screen;
use windows::{
    core::{w, Error, Owned, Result, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::VK_ESCAPE, WindowsAndMessaging::*},
    },
};

const CLASS: PCWSTR = w!("PomDesk.Above");

pub struct Above {
    pub root: HWND,
    previous: HWND,
    previous_thread: u32,
}

unsafe extern "system" fn procedure(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            let _ = PostMessageW(Some(h), WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0));
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        _ => DefWindowProcW(h, msg, w, l),
    }
}

unsafe fn create(screens: &[Screen], previous: HWND) -> Result<Above> {
    let first = screens.first().ok_or(Error::from(E_INVALIDARG))?.full;
    let (mut left, mut top, mut right, mut bottom) =
        (first.x, first.y, first.right(), first.bottom());
    for screen in &screens[1..] {
        left = left.min(screen.full.x);
        top = top.min(screen.full.y);
        right = right.max(screen.full.right());
        bottom = bottom.max(screen.full.bottom());
    }
    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
    let class = WNDCLASSW {
        hInstance: instance,
        lpfnWndProc: Some(procedure),
        lpszClassName: CLASS,
        ..Default::default()
    };
    if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
        return Err(Error::from_thread());
    }
    let root = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        CLASS,
        w!("PomDesk"),
        WS_POPUP | WS_CLIPCHILDREN,
        left,
        top,
        right - left,
        bottom - top,
        None,
        None,
        Some(instance),
        None,
    )?;
    let above = Above {
        root,
        previous,
        previous_thread: GetWindowThreadProcessId(previous, None),
    };
    // Start with an empty region so a newly shown host never covers the desktop.
    above.sync()?;
    Ok(above)
}

pub unsafe fn show(screens: &[Screen]) -> Result<Above> {
    let above = create(screens, GetForegroundWindow())?;
    SetWindowPos(
        above.root,
        Some(HWND_TOPMOST),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE,
    )?;
    let _ = SetForegroundWindow(above.root);
    Ok(above)
}

impl Above {
    // The host has no pixels or hit-test area outside visible panels. Unlike
    // HTTRANSPARENT this also passes clicks to other processes.
    pub unsafe fn sync(&self) -> Result<()> {
        let mut origin = RECT::default();
        GetWindowRect(self.root, &mut origin)?;
        let union = Owned::new(CreateRectRgn(0, 0, 0, 0));
        let shape = Owned::new(CreateRectRgn(0, 0, 0, 0));
        if union.is_invalid() || shape.is_invalid() {
            return Err(Error::from(E_OUTOFMEMORY));
        }
        let mut next = GetWindow(self.root, GW_CHILD);
        while let Ok(child) = next {
            next = GetWindow(child, GW_HWNDNEXT);
            if !IsWindowVisible(child).as_bool() {
                continue;
            }
            let mut rect = RECT::default();
            GetWindowRect(child, &mut rect)?;
            if GetWindowRgn(child, *shape) == RGN_ERROR
                || OffsetRgn(*shape, rect.left - origin.left, rect.top - origin.top) == RGN_ERROR
                || CombineRgn(Some(*union), Some(*union), Some(*shape), RGN_OR) == RGN_ERROR
            {
                return Err(Error::from(E_FAIL));
            }
        }
        if GetWindowRgn(self.root, *shape) != RGN_ERROR && EqualRgn(*union, *shape).as_bool() {
            return Ok(());
        }
        if SetWindowRgn(self.root, Some(*union), true) == 0 {
            return Err(Error::from(E_FAIL));
        }
        std::mem::forget(union); // SetWindowRgn transfers ownership to Windows.
        Ok(())
    }
}

impl Drop for Above {
    fn drop(&mut self) {
        unsafe {
            if GetForegroundWindow() == self.root
                && self.previous_thread != 0
                && GetWindowThreadProcessId(self.previous, None) == self.previous_thread
                && IsWindowVisible(self.previous).as_bool()
                && !IsIconic(self.previous).as_bool()
            {
                let _ = SetForegroundWindow(self.previous);
            }
            let _ = DestroyWindow(self.root);
        }
    }
}
