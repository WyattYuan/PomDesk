use crate::{
    geometry::*,
    image::Image,
    model::{Content, Group},
    ole,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    mem::size_of,
    path::PathBuf,
    rc::Rc,
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};
pub const CONTROL: PCWSTR = w!("PomDesk.Control.1");
pub const CARD: PCWSTR = w!("PomDesk.Box.1");
pub const FILE_OWNER: PCWSTR = w!("PomDesk.FileOperation.1");
pub const BACKUP_FAILED: u32 = WM_APP + 18;
pub const REBIND: u32 = WM_APP + 1;
pub const TRAY: u32 = WM_APP + 2;
pub const IMAGES: u32 = WM_APP + 3;
pub const WALL: u32 = WM_APP + 4;
pub const TRANSFER: u32 = WM_APP + 5;
pub const SAVE_FAILED: u32 = WM_APP + 6;
pub const MENU: u32 = WM_APP + 7;
pub const QUIT: u32 = WM_APP + 8;
pub const REFRESH: u32 = WM_APP + 9;
pub const PREVIEW: u32 = WM_APP + 10;
pub const ABORT: u32 = WM_APP + 11;
pub const DIR_CHANGED: u32 = WM_APP + 12;
pub const SETTINGS: u32 = WM_APP + 15;
pub const JOB: u32 = WM_APP + 17;
pub const UPGRADE: u32 = WM_APP + 19;
pub const AGENT: u32 = WM_APP + 20;
pub const SHELL_DONE: u32 = WM_APP + 21;
pub const FILES: u32 = WM_APP + 16;
pub const BARRIER: u32 = WM_APP + 13;
pub const DESKTOP_COMMAND: u32 = WM_APP + 14;

thread_local! {
 static DEFERRED:RefCell<VecDeque<MSG>>=const {RefCell::new(VecDeque::new())};
 static HUB: Cell<HWND> = const {Cell::new(HWND(std::ptr::null_mut()))};
 static TASKBAR: Cell<u32> = const {Cell::new(0)};
}
pub fn deferred() -> Option<MSG> {
    DEFERRED.with(|q| q.borrow_mut().pop_front())
}
pub unsafe fn signal(m: u32) {
    HUB.with(|cell| {
        let h = cell.get();
        if !h.is_invalid() {
            let _ = PostMessageW(Some(h), m, WPARAM(0), LPARAM(0));
        }
    });
}
fn rect(r: RECT) -> R {
    R::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}
pub fn point(p: POINT) -> Point {
    Point::new(p.x, p.y)
}
pub fn cursor() -> Point {
    unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        point(p)
    }
}
unsafe extern "system" fn monitor(m: HMONITOR, _: HDC, _: *mut RECT, p: LPARAM) -> BOOL {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(m, &mut info.monitorInfo).as_bool() {
        let mut x = 96;
        let mut y = 96;
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        let id = crate::displays::monitor_id(&info.szDevice);
        let screen = Screen {
            name: id,
            area: rect(info.monitorInfo.rcWork),
            full: rect(info.monitorInfo.rcMonitor),
            dpi: (x as i32).clamp(72, 768),
        };
        let screens = &mut *(p.0 as *mut Vec<Screen>);
        if screen.area.w > 0 && screen.area.h > 0 {
            if info.monitorInfo.dwFlags & 1 != 0 {
                screens.insert(0, screen)
            } else {
                screens.push(screen)
            }
        }
    }
    TRUE
}
pub unsafe fn screens() -> Result<Vec<Screen>> {
    let mut list = vec![];
    EnumDisplayMonitors(
        None,
        None,
        Some(monitor),
        LPARAM(&mut list as *mut _ as isize),
    )
    .ok()?;
    if list.is_empty() {
        return Err(Error::from(E_FAIL));
    }
    crate::displays::stabilize(&mut list);
    Ok(list)
}
unsafe fn pid(h: HWND) -> u32 {
    let mut n = 0;
    GetWindowThreadProcessId(h, Some(&mut n));
    n
}
pub unsafe fn desktop() -> Option<HWND> {
    let owner = pid(GetShellWindow());
    if owner == 0 {
        return None;
    }
    for class in [w!("Progman"), w!("WorkerW")] {
        let mut prev = None;
        while let Ok(root) = FindWindowExW(None, prev, class, None) {
            prev = Some(root);
            if pid(root) == owner
                && FindWindowExW(Some(root), None, w!("SHELLDLL_DefView"), None)
                    .is_ok_and(|v| pid(v) == owner)
            {
                return Some(root);
            }
        }
    }
    None
}
pub unsafe fn module() -> Result<HINSTANCE> {
    Ok(GetModuleHandleW(None)?.into())
}
pub unsafe fn icon() -> Result<HICON> {
    LoadIconW(Some(module()?), PCWSTR(101 as *const u16))
}
pub unsafe fn create_hub(title: &HSTRING) -> Result<HWND> {
    TASKBAR.set(RegisterWindowMessageW(w!("TaskbarCreated")));
    let inst = module()?;
    for (class, is_owner) in [(CONTROL, false), (CARD, false), (FILE_OWNER, true)] {
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            hInstance: inst,
            lpfnWndProc: Some(if is_owner {
                crate::file_menu::owner_proc
            } else {
                procedure
            }),
            hIcon: icon()?,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_thread());
        }
    }
    let h = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        CONTROL,
        title,
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        Some(inst),
        None,
    )?;
    HUB.set(h);
    Ok(h)
}
pub unsafe fn destroy_hub(h: HWND) {
    HUB.set(HWND::default());
    let _ = DestroyWindow(h);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dest {
    pub id: u64,
    pub tab: usize,
    pub before: usize,
    pub over: Option<usize>,
    pub heading: bool,
    pub tab_bar: bool,
}
pub struct Incoming {
    pub target: Dest,
    pub effect: crate::transfer::Action,
    pub generation: u64,
    pub window: HWND,
    pub paths: Vec<PathBuf>,
    pub keys: ole::Keys,
    pub origins: crate::transfer::Origins,
}
#[derive(Default)]
pub struct Inbox {
    pub preview: Cell<Option<Dest>>,
    pub drops: RefCell<VecDeque<Incoming>>,
    pub hint: RefCell<Option<(PathBuf, ole::Keys, crate::transfer::Action)>>,
}
#[derive(Default)]
pub struct Targets {
    pub grid: Option<Grid>,
    files: HWND,
    area: R,
    pub generation: u64,
    children: HashMap<usize, PathBuf>,
    tabs: Vec<Spot>,
    active: usize,
}
enum Spot {
    Empty,
    Managed(PathBuf),
    Folder(PathBuf),
    Disabled,
}
impl Targets {
    pub fn update(
        &mut self,
        group: &Group,
        slots: &[crate::pages::Slot],
        active: usize,
        nav: &crate::navigation::Navigation,
        grid: Grid,
    ) {
        self.grid = Some(grid);
        self.tabs = slots
            .iter()
            .map(|slot| match &group.tabs[slot.tab].content {
                Content::Folder(p) => Spot::Folder(nav.current(group, slot.tab, p).to_owned()),
                Content::Managed(p) => Spot::Managed(nav.current(group, slot.tab, p).to_owned()),
                Content::Links(paths) if paths.is_empty() => Spot::Empty,
                _ => Spot::Disabled,
            })
            .collect();
        self.active = active;
    }
    fn pin(
        &self,
        target: Dest,
        paths: &[PathBuf],
        origins: &mut crate::transfer::Origins,
    ) -> std::io::Result<()> {
        let dir = match self.tabs.get(target.tab) {
            Some(Spot::Folder(dir)) => target
                .over
                .and_then(|v| self.children.get(&v))
                .filter(|p| !paths.contains(p))
                .unwrap_or(dir),
            Some(Spot::Managed(dir)) => dir,
            _ => return Ok(()),
        };
        origins.pin_directory(dir)
    }
    pub fn action(
        &self,
        target: Dest,
        paths: &[PathBuf],
        keys: ole::Keys,
    ) -> Option<crate::transfer::Action> {
        use crate::transfer::{same_volume, Action};
        if target.heading && keys.alt {
            return keys.action(Action::Link);
        }
        let action = match self.tabs.get(target.tab)? {
            Spot::Disabled => return None,
            Spot::Folder(dest) if paths.iter().any(|path| !same_volume(path, dest)) => Action::Copy,
            _ => Action::Move,
        };
        keys.action(action)
    }
    pub fn hit(&self, p: Point) -> Hit {
        if self.area.has(p) {
            return unsafe { crate::native::hit(self.files, self.area.local(p)) }
                .map_or(Hit::Blank, Hit::Item);
        }
        self.grid.as_ref().map_or(Hit::Blank, |grid| grid.hit(p))
    }
    pub fn at(&self, id: u64, p: Point) -> Option<Dest> {
        let grid = self.grid.as_ref()?;
        let hit = self.hit(p);
        let (tab, before) = match hit {
            Hit::Tab(i) => (i, usize::MAX),
            Hit::Title | Hit::Folder => (self.active, usize::MAX),
            Hit::Item(i) => {
                let after = unsafe { crate::native::bounds(self.files, i) }
                    .is_some_and(|r| self.area.local(p).x > r.center().x);
                (self.active, i + usize::from(after))
            }
            Hit::Blank => (self.active, grid.count),
            _ => return None,
        };
        let over = match hit {
            Hit::Item(i) => Some(i),
            _ => None,
        };
        let heading = matches!(hit, Hit::Title | Hit::Folder);
        let tab_bar = matches!(hit, Hit::Tab(_));
        (heading || !matches!(self.tabs.get(tab), None | Some(Spot::Disabled))).then_some(Dest {
            id,
            tab,
            before,
            over,
            heading,
            tab_bar,
        })
    }
}
struct Frame {
    files: crate::native::FileView,
    surface: RefCell<Option<Image>>,
    targets: Rc<RefCell<Targets>>,
    live: Cell<bool>,
}
pub struct Panel {
    pub hwnd: HWND,
    pub rect: R,
    radius: i32,
    alpha: u8,
    pub screen: usize,
    pub dpi: i32,
    frame: Box<Frame>,
    registration: Option<ole::Registration>,
    child_registration: Option<ole::Registration>,
}
impl Panel {
    unsafe fn layer(root: HWND, title: &HSTRING, hint: bool) -> Result<Self> {
        let mut frame = Box::new(Frame {
            files: Default::default(),
            surface: RefCell::new(None),
            targets: Rc::default(),
            live: Cell::new(true),
        });
        let mut ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let mut style = WS_CHILD | WS_CLIPSIBLINGS;
        if hint {
            ex |= WS_EX_TRANSPARENT;
            style |= WS_DISABLED;
        }
        let h = CreateWindowExW(
            ex,
            CARD,
            title,
            style,
            0,
            0,
            1,
            1,
            Some(root),
            None,
            Some(module()?),
            None,
        )?;
        SetWindowLongPtrW(h, GWLP_USERDATA, frame.as_mut() as *mut _ as isize);
        let panel = Self {
            hwnd: h,
            rect: R::default(),
            radius: 12,
            alpha: 255,
            screen: 0,
            dpi: 0,
            frame,
            registration: None,
            child_registration: None,
        };
        SetLayeredWindowAttributes(h, COLORREF(0), if hint { 232 } else { 255 }, LWA_ALPHA)?;
        Ok(panel)
    }
    pub unsafe fn set_alpha(&mut self, alpha: u8) -> Result<()> {
        if self.alpha != alpha {
            SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA)?;
            self.alpha = alpha;
        }
        Ok(())
    }
    pub unsafe fn hint(root: HWND) -> Result<Self> {
        Self::layer(root, &HSTRING::from("PomDesk Drag"), true)
    }
    pub unsafe fn create(root: HWND, id: u64, inbox: Rc<Inbox>) -> Result<Self> {
        let mut panel = Self::layer(root, &HSTRING::from(format!("PomDesk {id}")), false)?;
        panel.frame.files.create(panel.hwnd)?;
        SetWindowLongPtrW(
            panel.hwnd,
            GWL_STYLE,
            GetWindowLongPtrW(panel.hwnd, GWL_STYLE) | WS_CLIPCHILDREN.0 as isize,
        );
        let register = |h, child: bool| {
            let targets = panel.frame.targets.clone();
            let inbox = inbox.clone();
            ole::register(h, move |event| {
                let acceptance = match &event {
                    ole::Event::Hover { x, y, paths, keys } => Some((*x, *y, &paths[..], *keys)),
                    ole::Event::Drop {
                        x, y, paths, keys, ..
                    } => Some((*x, *y, &paths[..], *keys)),
                    ole::Event::Leave => None,
                }
                .and_then(|(x, y, paths, keys)| {
                    let map = targets.try_borrow().ok()?;
                    let p = Point::new(x, y);
                    let dest = map.at(id, if child { map.area.to_screen(p) } else { p })?;
                    let action = map.action(dest, paths, keys)?;
                    Some((dest, action, paths.first()?.clone(), keys))
                });
                let action = acceptance.as_ref().map(|v| v.1);
                let (preview, hint) = match (acceptance, event) {
                    (
                        Some((dest, effect, _, _)),
                        ole::Event::Drop {
                            paths,
                            keys,
                            mut origins,
                            ..
                        },
                    ) => {
                        let state = targets.try_borrow().ok()?;
                        if !(dest.heading && keys.alt)
                            && state.pin(dest, &paths, &mut origins).is_err()
                        {
                            inbox.preview.set(None);
                            inbox.hint.replace(None);
                            signal(PREVIEW);
                            return None;
                        }
                        inbox.drops.borrow_mut().push_back(Incoming {
                            target: dest,
                            effect,
                            generation: state.generation,
                            window: state.files,
                            paths,
                            keys,
                            origins,
                        });
                        signal(TRANSFER);
                        (None, None)
                    }
                    (Some((dest, effect, path, keys)), ole::Event::Hover { .. }) => {
                        (Some(dest), Some((path, keys, effect)))
                    }
                    _ => (None, None),
                };
                let changed = inbox.preview.replace(preview) != preview;
                let hint_changed = *inbox.hint.borrow() != hint;
                if changed || hint_changed {
                    *inbox.hint.borrow_mut() = hint;
                    signal(PREVIEW);
                }
                action
            })
        };
        panel.registration = Some(register(panel.hwnd, false)?);
        panel.child_registration = Some(register(panel.files().hwnd(), true)?);
        Ok(panel)
    }
    #[cfg(test)]
    pub fn target_for_test(&self, child: bool) -> &windows::Win32::System::Ole::IDropTarget {
        &if child {
            &self.child_registration
        } else {
            &self.registration
        }
        .as_ref()
        .unwrap()
        .1
    }
    pub fn files(&self) -> &crate::native::FileView {
        &self.frame.files
    }
    pub fn live(&self) -> bool {
        self.frame.live.get()
    }
    pub fn targets(&self) -> std::cell::Ref<'_, Targets> {
        self.frame.targets.borrow()
    }
    pub fn set_targets(
        &self,
        g: &Group,
        slots: &[crate::pages::Slot],
        active: usize,
        nav: &crate::navigation::Navigation,
        grid: Grid,
        children: Option<HashMap<usize, PathBuf>>,
    ) {
        let mut targets = self.frame.targets.borrow_mut();
        if let Some(children) = children {
            targets.generation = targets.generation.wrapping_add(1);
            targets.children = children;
        }
        targets.files = self.files().hwnd();
        targets.area = self.files().area();
        targets.update(g, slots, active, nav, grid)
    }
    pub fn surface(&self) -> std::cell::RefMut<'_, Option<Image>> {
        self.frame.surface.borrow_mut()
    }
    pub fn reposition(&mut self) {
        self.rect = R::default();
    }
    pub unsafe fn contains(&self, pt: Point) -> bool {
        if !self.rect.has(pt) {
            return false;
        }
        let point = self.rect.local(pt);
        let shape = Owned::new(CreateRectRgn(0, 0, 0, 0));
        !shape.is_invalid()
            && GetWindowRgn(self.hwnd, *shape) != RGN_ERROR
            && PtInRegion(*shape, point.x, point.y).as_bool()
    }
    pub unsafe fn raise(&self) {
        let _ = SetWindowPos(
            self.hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        );
    }
    pub fn set_radius(&mut self, value: i32) {
        if self.radius != value {
            self.rect = R::default();
            self.radius = value;
        }
    }
    pub unsafe fn present(&mut self, root: HWND, screen: usize, rect: R, dpi: i32) -> Result<()> {
        self.screen = screen;
        if self.rect != rect || self.dpi != dpi {
            let mut p = POINT {
                x: rect.x,
                y: rect.y,
            };
            ScreenToClient(root, &mut p).ok()?;
            if self.rect.w != rect.w || self.rect.h != rect.h || self.dpi != dpi {
                let dia = scale(2 * self.radius, dpi).max(1);
                let region = CreateRoundRectRgn(0, 0, rect.w + 1, rect.h + 1, dia, dia);
                if region.is_invalid() || SetWindowRgn(self.hwnd, Some(region), false) == 0 {
                    let _ = DeleteObject(region.into());
                    return Err(Error::from_thread());
                }
            }
            let flags = SWP_SHOWWINDOW
                | SWP_NOACTIVATE
                | if self.dpi == 0 {
                    SET_WINDOW_POS_FLAGS(0)
                } else {
                    SWP_NOZORDER
                };
            SetWindowPos(self.hwnd, Some(HWND_TOP), p.x, p.y, rect.w, rect.h, flags)?;
            self.rect = rect;
            self.dpi = dpi;
        }
        let _ = InvalidateRect(Some(self.hwnd), None, false);
        let _ = UpdateWindow(self.hwnd);
        if !self.files().hwnd().is_invalid() {
            let _ = UpdateWindow(self.files().hwnd());
        }
        Ok(())
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            self.child_registration.take();
            self.registration.take();
            if self.live() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn procedure(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let hub = HUB.get();
    if h == hub {
        if (REBIND..=SHELL_DONE).contains(&m) {
            DEFERRED.with(|queue| {
                let mut q = queue.borrow_mut();
                if !q
                    .iter()
                    .any(|msg| msg.message == m && msg.wParam == w && msg.lParam == l)
                {
                    q.push_back(MSG {
                        hwnd: h,
                        message: m,
                        wParam: w,
                        lParam: l,
                        ..Default::default()
                    });
                    let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
                }
            });
            return LRESULT(0);
        }
        if m == TASKBAR.get() && m != 0 {
            signal(REBIND);
            return LRESULT(0);
        }
        match m {
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DPICHANGED
            | WM_DEVICECHANGE | WM_TIMECHANGE | WM_POWERBROADCAST => {
                signal(REFRESH);
                return LRESULT(0);
            }
            WM_CLOSE => {
                signal(QUIT);
                return LRESULT(0);
            }
            WM_ENDSESSION if w.0 != 0 => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Frame;
    if !ptr.is_null() {
        let frame = &*ptr;
        match m {
            WM_NOTIFYFORMAT => return LRESULT(2),
            WM_NOTIFY => {
                if let Some(r) = frame.files.notify(l) {
                    return r;
                }
            }
            WM_NCDESTROY => {
                frame.live.set(false);
                SetWindowLongPtrW(h, GWLP_USERDATA, 0);
                signal(REBIND);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_PAINT | WM_PRINTCLIENT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = if m == WM_PAINT {
                    BeginPaint(h, &mut ps)
                } else {
                    let _ = GetClientRect(h, &mut ps.rcPaint);
                    HDC(w.0 as _)
                };
                if let Ok(surface) = frame.surface.try_borrow() {
                    if let Some(image) = surface.as_ref() {
                        let r = rect(ps.rcPaint);
                        let _ = BitBlt(dc, r.x, r.y, r.w, r.h, Some(image.dc), r.x, r.y, SRCCOPY);
                    }
                }
                if m == WM_PAINT {
                    let _ = EndPaint(h, &ps);
                }
                return LRESULT(0);
            }
            WM_CANCELMODE => signal(ABORT),
            WM_CLOSE => return LRESULT(0),
            WM_SETCURSOR => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let _ = ScreenToClient(h, &mut p);
                if let Ok(map) = frame.targets.try_borrow() {
                    if let Some(grid) = &map.grid {
                        let cur = cursor_id(grid.hit(point(p)));
                        SetCursor(LoadCursorW(None, cur).ok());
                        return LRESULT(1);
                    }
                }
            }
            _ => {}
        }
    }
    DefWindowProcW(h, m, w, l)
}
pub fn cursor_id(hit: Hit) -> PCWSTR {
    match hit {
        Hit::Edge(e) if (e.left && e.top) || (e.right && e.bottom) => IDC_SIZENWSE,
        Hit::Edge(e) if (e.left && e.bottom) || (e.right && e.top) => IDC_SIZENESW,
        Hit::Edge(e) if e.left || e.right => IDC_SIZEWE,
        Hit::Edge(_) => IDC_SIZENS,
        Hit::Lock
        | Hit::View
        | Hit::Retry
        | Hit::PreviewLegacy
        | Hit::KeepDesktop
        | Hit::ChangePath
        | Hit::Back
        | Hit::Folder
        | Hit::Tab(_)
        | Hit::Menu
        | Hit::Fold
        | Hit::Next
        | Hit::Prev => IDC_HAND,
        _ => IDC_ARROW,
    }
}
