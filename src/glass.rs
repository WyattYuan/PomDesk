//! Private popup loop for box commands. The caller owns the HMENU and command IDs.
mod paint;
mod window;

use crate::{
    geometry::{scale, Point, R},
    host, image,
};
use std::mem::size_of;
use window::Popup;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
};

pub use image::Mask;

enum Target {
    Separator,
    Command(u32),
    Child(Menu),
}

struct Row {
    y: i32,
    height: i32,
    text: String,
    icon: Option<Mask>,
    target: Target,
    enabled: bool,
    checked: bool,
}

struct Menu {
    rows: Vec<Row>,
    width: i32,
    height: i32,
}

#[derive(Clone, Copy)]
struct Style {
    dpi: i32,
    dark: bool,
    area: R,
}

impl Style {
    fn px(self, dip: i32) -> i32 {
        scale(dip, self.dpi)
    }

    unsafe fn at(at: Point, dpi: u32, dark: bool) -> Result<Self> {
        let m = MonitorFromPoint(POINT { x: at.x, y: at.y }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as _,
            ..Default::default()
        };
        GetMonitorInfoW(m, &mut info).ok()?;
        let r = info.rcWork;
        let (mut x, mut y) = (dpi, dpi);
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        Ok(Self {
            dpi: x.clamp(72, 768) as i32,
            dark,
            area: R::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
        })
    }
}

impl Menu {
    unsafe fn read(
        menu: HMENU,
        style: Style,
        dc: HDC,
        icon: &impl Fn(u32, &str) -> Option<Mask>,
        nested: bool,
    ) -> Result<Self> {
        let px = |n| style.px(n);
        let label = image::Label::new("Microsoft YaHei UI", px(14), 0, false);
        let mut width = px(if nested { 192 } else { 212 });
        let mut y = px(7);
        let mut rows = Vec::new();
        for pos in 0..GetMenuItemCount(Some(menu)) {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as _,
                fMask: MIIM_FTYPE | MIIM_STATE | MIIM_ID | MIIM_SUBMENU | MIIM_STRING,
                ..Default::default()
            };
            GetMenuItemInfoW(menu, pos as u32, true, &mut info)?;
            let separator = info.fType.contains(MFT_SEPARATOR);
            let mut title = vec![0; info.cch as usize + 1];
            info.dwTypeData = PWSTR(title.as_mut_ptr());
            info.cch = title.len() as u32;
            GetMenuItemInfoW(menu, pos as u32, true, &mut info)?;
            let text = String::from_utf16_lossy(&title[..info.cch as usize]).replace("&&", "&");
            let (id, target) = if separator {
                (0, Target::Separator)
            } else if !info.hSubMenu.is_invalid() {
                (
                    u32::MAX,
                    Target::Child(Self::read(info.hSubMenu, style, dc, icon, true)?),
                )
            } else {
                (info.wID, Target::Command(info.wID))
            };
            let height = px(if separator { 11 } else { 32 });
            if !separator {
                width = width.max(px(76) + label.measure(dc, &text));
            }
            rows.push(Row {
                y,
                height,
                icon: if separator { None } else { icon(id, &text) },
                text,
                target,
                enabled: !separator && info.fState.0 & MFS_DISABLED.0 == 0,
                checked: info.fState.contains(MFS_CHECKED),
            });
            y += height;
        }
        let height = y + px(7);
        // Let Windows provide scrolling when an entire level cannot fit.
        if rows.is_empty() || height > style.area.h || width > style.area.w {
            return Err(E_NOTIMPL.into());
        }
        Ok(Self {
            rows,
            width,
            height,
        })
    }

    fn position(&self, style: Style, at: Point, parent: Option<R>) -> R {
        let work = style.area;
        let mut point = at;
        if let Some(parent) = parent {
            let gap = style.px(3);
            point.x = parent.right() + gap;
            if point.x + self.width > work.right() {
                point.x = parent.x - gap - self.width;
            }
            point.y -= style.px(7);
        }
        R::new(
            point.x.clamp(work.x, work.right() - self.width),
            point.y.clamp(work.y, work.bottom() - self.height),
            self.width,
            self.height,
        )
    }

    fn step(&self, current: Option<usize>, backwards: bool) -> Option<usize> {
        let n = self.rows.len();
        let start = current.unwrap_or(if backwards { 0 } else { n - 1 });
        (1..=n)
            .map(|i| (start + if backwards { n - i } else { i }) % n)
            .find(|&i| self.rows[i].enabled)
    }
}

const OPEN_TIMER: usize = 1;
const CANCEL: u32 = WM_APP + 100;

struct Session<'a> {
    stack: Vec<Popup<'a>>,
    root: HWND,
    pending: Option<(usize, Option<usize>)>,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        // Destroy owned popups before Windows destroys them with their owner.
        while self.stack.pop().is_some() {}
    }
}

impl<'a> Session<'a> {
    unsafe fn select(&mut self, level: usize, row: Option<usize>) -> Result<()> {
        self.stack.truncate(level + 1);
        self.stack[level].highlight(row)
    }

    unsafe fn activate(&mut self, keyboard: bool) -> Result<Option<u32>> {
        let parent = self.stack.last().unwrap();
        let Some(row) = parent.hot.map(|i| &parent.menu.rows[i]) else {
            return Ok(None);
        };
        match &row.target {
            Target::Child(menu) => {
                let at = Point::new(parent.frame.x, parent.frame.y + row.y);
                let frame = menu.position(parent.style, at, Some(parent.frame));
                let hot = keyboard.then(|| menu.step(None, false)).flatten();
                self.stack
                    .push(Popup::open(self.root, menu, parent.style, frame, hot)?);
            }
            Target::Command(id) => return Ok(Some(*id)),
            Target::Separator => {}
        }
        Ok(None)
    }

    fn hit(&self, point: Point) -> Option<(usize, Option<usize>)> {
        let level = self.stack.iter().rposition(|p| p.frame.has(point))?;
        let p = &self.stack[level];
        let y = point.y - p.frame.y;
        let row = p
            .menu
            .rows
            .iter()
            .position(|r| r.enabled && (r.y..r.y + r.height).contains(&y));
        Some((level, row))
    }

    unsafe fn cancel_timer(&mut self) {
        if self.pending.take().is_some() {
            let _ = KillTimer(Some(self.root), OPEN_TIMER);
        }
    }

    unsafe fn hover(&mut self, point: Point) -> Result<()> {
        let hit = self.hit(point);
        if self.pending.is_some() && self.pending == hit {
            return Ok(());
        }
        self.cancel_timer();
        let Some((level, row)) = hit else {
            // Crossing the gap must not dismiss the child.
            return self.stack.last_mut().unwrap().highlight(None);
        };
        let popup = &self.stack[level];
        let has_child = level + 1 < self.stack.len();
        if has_child && popup.hot == row {
            return Ok(());
        }
        let open = row.is_some_and(|i| matches!(popup.menu.rows[i].target, Target::Child(_)));
        if !has_child {
            self.select(level, row)?;
        }
        // Give diagonal pointer paths a chance to reach the open submenu.
        if has_child || open {
            if SetTimer(Some(self.root), OPEN_TIMER, 200, None) == 0 {
                return Err(Error::from_thread());
            }
            self.pending = hit;
        }
        Ok(())
    }

    unsafe fn run(mut self, owner: HWND) -> Result<Option<u32>> {
        let mut pressed = None;
        let mut message = MSG::default();
        loop {
            match GetMessageW(&mut message, None, 0, 0).0 {
                -1 => return Err(Error::from_thread()),
                0 => {
                    PostQuitMessage(message.wParam.0 as i32);
                    return Ok(None);
                }
                _ => {}
            }
            let msg = message.message;
            if message.hwnd != self.root {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
                if message.hwnd == owner
                    && matches!(msg, host::QUIT | host::ABORT | host::REBIND | WM_CLOSE)
                {
                    return Ok(None);
                }
                continue;
            }
            if GetFocus() != self.root || GetCapture() != self.root {
                return Ok(None);
            }
            let level = self.stack.len() - 1;
            let point = || {
                let x = message.lParam.0 as i16 as i32;
                let y = (message.lParam.0 >> 16) as i16 as i32;
                self.stack[0].frame.to_screen(Point::new(x, y))
            };
            match msg {
                CANCEL | WM_CLOSE | WM_CANCELMODE | WM_SYSKEYDOWN => return Ok(None),
                WM_MOUSEMOVE => self.hover(point())?,
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP => {
                    let Some((index, row)) = self.hit(point()) else {
                        return Ok(None);
                    };
                    self.cancel_timer();
                    self.select(index, row)?;
                    if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN) {
                        pressed = Some((index, row, msg));
                    } else if pressed.take() == Some((index, row, msg - 1)) {
                        if let Some(id) = self.activate(false)? {
                            return Ok(Some(id));
                        }
                    }
                }
                WM_MBUTTONDOWN | WM_XBUTTONDOWN => return Ok(None),
                WM_TIMER if message.wParam.0 == OPEN_TIMER => {
                    if let Some((i, row)) = self.pending {
                        self.cancel_timer();
                        self.select(i, row)?;
                        self.activate(false)?;
                    }
                }
                WM_KEYDOWN => {
                    pressed = None;
                    self.cancel_timer();
                    let key = VIRTUAL_KEY(message.wParam.0 as u16);
                    let popup = &self.stack[level];
                    match key {
                        VK_ESCAPE | VK_LEFT if level > 0 => {
                            self.stack.pop();
                        }
                        VK_ESCAPE | VK_F10 => return Ok(None),
                        VK_DOWN | VK_UP | VK_HOME | VK_END | VK_TAB => {
                            let reset = matches!(key, VK_HOME | VK_END);
                            let back = matches!(key, VK_UP | VK_END)
                                || (key == VK_TAB && GetKeyState(VK_SHIFT.0 as i32) < 0);
                            let next = popup.menu.step(if reset { None } else { popup.hot }, back);
                            self.select(level, next)?;
                        }
                        VK_RIGHT | VK_RETURN | VK_SPACE => {
                            if let Some(id) = self.activate(true)? {
                                if key != VK_RIGHT {
                                    return Ok(Some(id));
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {
                    DispatchMessageW(&message);
                }
            }
        }
    }
}

pub unsafe fn track(
    owner: HWND,
    menu: HMENU,
    at: Point,
    dpi: u32,
    dark: bool,
    icon: impl Fn(u32, &str) -> Option<Mask>,
) -> Result<Option<u32>> {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as _,
        ..Default::default()
    };
    SystemParametersInfoW(
        SPI_GETHIGHCONTRAST,
        contrast.cbSize,
        Some((&raw mut contrast).cast()),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    )?;
    if contrast.dwFlags.contains(HCF_HIGHCONTRASTON) {
        return Err(E_NOTIMPL.into());
    }
    let style = Style::at(at, dpi, dark)?;
    let menu = Menu::read(menu, style, image::Image::new(1, 1)?.dc, &icon, false)?;
    let frame = menu.position(style, at, None);
    let popup = Popup::open(owner, &menu, style, frame, None)?;
    let root = popup.hwnd;
    let _ = SetForegroundWindow(root);
    let _ = SetFocus(Some(root));
    SetCapture(root);
    let foreground = GetForegroundWindow();
    if GetCapture() != root
        || GetFocus() != root
        || (!foreground.is_invalid() && foreground != root)
    {
        return Err(E_FAIL.into());
    }
    Session {
        stack: vec![popup],
        root,
        pending: None,
    }
    .run(owner)
}
