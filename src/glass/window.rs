use super::*;
use image::Image;
use windows::Win32::{
    Graphics::Dwm::*, System::LibraryLoader::GetModuleHandleW, UI::Controls::MARGINS,
};

const CLASS: PCWSTR = w!("PomDesk.BoxMenu.1");

pub(super) struct Popup<'a> {
    pub hwnd: HWND,
    pub menu: &'a Menu,
    pub frame: R,
    pub style: Style,
    pub hot: Option<usize>,
    image: Option<Image>,
    acrylic: bool,
}

impl Drop for Popup<'_> {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            if GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as _),
        WM_PAINT | WM_PRINTCLIENT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = if msg == WM_PAINT {
                BeginPaint(hwnd, &mut ps)
            } else {
                let _ = GetClientRect(hwnd, &mut ps.rcPaint);
                HDC(w.0 as _)
            };
            let src = HDC(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as _);
            if !src.is_invalid() {
                let r = ps.rcPaint;
                let _ = BitBlt(
                    dc,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    Some(src),
                    r.left,
                    r.top,
                    SRCCOPY,
                );
            }
            if msg == WM_PAINT {
                let _ = EndPaint(hwnd, &ps);
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS | WM_CAPTURECHANGED => {
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0 {
                let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        WM_CLOSE | WM_CANCELMODE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            let _ = PostMessageW(Some(hwnd), CANCEL, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, w, l)
}

unsafe fn backdrop(hwnd: HWND, style: Style, frame: R) -> Result<bool> {
    let attribute = |name, value: i32| {
        DwmSetWindowAttribute(
            hwnd,
            name,
            (&raw const value).cast(),
            size_of::<i32>() as u32,
        )
    };
    let _ = attribute(DWMWA_USE_IMMERSIVE_DARK_MODE, style.dark as i32);
    let margins = MARGINS {
        cxLeftWidth: -1,
        ..Default::default()
    };
    if attribute(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW.0).is_ok()
        && DwmExtendFrameIntoClientArea(hwnd, &margins).is_ok()
    {
        let _ = attribute(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
        let _ = attribute(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE as i32);
        return Ok(true);
    }
    // On older Windows builds use a tinted layered popup, without sampling the desktop.
    let flags = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, flags | WS_EX_LAYERED.0 as isize);
    SetLayeredWindowAttributes(hwnd, COLORREF(0), 246, LWA_ALPHA)?;
    let diameter = style.px(16);
    let region = CreateRoundRectRgn(0, 0, frame.w + 1, frame.h + 1, diameter, diameter);
    if region.is_invalid() {
        return Err(Error::from_thread());
    }
    if SetWindowRgn(hwnd, Some(region), false) == 0 {
        let _ = DeleteObject(region.into());
        return Err(E_FAIL.into());
    }
    Ok(false)
}

impl<'a> Popup<'a> {
    pub unsafe fn open(
        owner: HWND,
        menu: &'a Menu,
        style: Style,
        frame: R,
        hot: Option<usize>,
    ) -> Result<Self> {
        let instance = GetModuleHandleW(None)?.into();
        if GetClassInfoW(Some(instance), CLASS, &mut WNDCLASSW::default()).is_err() {
            let class = WNDCLASSW {
                style: CS_DROPSHADOW,
                hInstance: instance,
                lpfnWndProc: Some(procedure),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(Error::from_thread());
            }
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("PomDesk"),
            WS_POPUP,
            frame.x,
            frame.y,
            frame.w,
            frame.h,
            Some(owner),
            None,
            Some(instance),
            None,
        )?;
        let mut popup = Self {
            hwnd,
            menu,
            style,
            frame,
            hot,
            image: None,
            acrylic: false,
        };
        popup.acrylic = backdrop(hwnd, style, frame)?;
        popup.highlight(hot)?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(hwnd);
        Ok(popup)
    }

    pub unsafe fn highlight(&mut self, hot: Option<usize>) -> Result<()> {
        if self.image.is_some() && hot == self.hot {
            return Ok(());
        }
        let image = paint::draw(self.menu, self.style, hot, self.acrylic)?;
        // Only the memory DC handle crosses the window-procedure boundary.
        SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, image.dc.0 as _);
        self.image = Some(image);
        self.hot = hot;
        let _ = InvalidateRect(Some(self.hwnd), None, false);
        Ok(())
    }
}
