//! Native selection, editing and Shell notifications with a virtual Direct2D file view.
mod input;
mod layout;
mod selection;
use crate::{
    canvas::{Canvas, Item, Theme},
    catalog::Catalog,
    geometry::*,
    host,
    image::Image,
    preferences::Renderer,
    view::filename,
};
use input::Interaction;
use layout::{DateRows, Metrics, Projection};
pub use selection::Edit;
use selection::Selection;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            Controls::*,
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
};

pub enum Event {
    Scroll,
    Drag(usize, Point, bool),
    ToggleSection(usize),
    Rename(Edit, String),
    SelectionError(String),
    Menu(Point),
}
#[derive(Default)]
struct Data {
    paths: Vec<PathBuf>,
    projection: Projection,
    labels: bool,
    first: usize,
    image_origin: usize,
    images: Vec<(usize, i32)>,
    hit_labels: RefCell<HashMap<usize, String>>,
}
#[derive(Default)]
pub struct FileView {
    canvas: RefCell<Option<Canvas>>,
    renderer: Cell<Renderer>,
    family: RefCell<String>,
    theme: RefCell<Option<Theme>>,
    interaction: Interaction,
    animations: Cell<bool>,
    read_only: Cell<bool>,
    page_dirty: Cell<bool>,
    draws: Cell<u64>,
    sections: RefCell<Vec<(usize, String, bool)>>,
    sections_changed: Cell<bool>,
    cut: RefCell<HashSet<PathBuf>>,
    failures: Cell<u32>,
    hwnd: Cell<HWND>,
    area: Cell<R>,
    data: RefCell<Data>,
    events: RefCell<VecDeque<Event>>,
    metrics: Cell<Metrics>,
    dates: Cell<DateRows>,
    tab: Cell<usize>,
    font: Cell<HFONT>,
    measure_dc: Cell<HDC>,
    list: Cell<HIMAGELIST>,
    edit: RefCell<Option<Edit>>,
    selection: RefCell<Selection>,
    checking: RefCell<Option<selection::Check>>,
    restoring: Cell<bool>,
}
unsafe fn send(h: HWND, m: u32, w: usize, l: isize) -> isize {
    SendMessageW(h, m, Some(WPARAM(w)), Some(LPARAM(l))).0
}
const FILE_AT: u32 = WM_APP + 0x5d0;
const SLOT_OF: u32 = FILE_AT + 1;
const COLUMN_SHIFT: u32 = SLOT_OF + 1;
const ROW_SHIFT: u32 = COLUMN_SHIFT + 1;
const CHECKED: u32 = ROW_SHIFT + 1;

pub unsafe fn hit(h: HWND, p: Point) -> Option<usize> {
    let index = send(h, FILE_AT, p.x as usize, p.y as isize);
    usize::try_from(index).ok()?.checked_sub(1)
}
pub unsafe fn bounds(h: HWND, index: usize) -> Option<R> {
    let slot = usize::try_from(send(h, SLOT_OF, index, 0))
        .ok()?
        .checked_sub(1)?;
    let mut r = slot_bounds(h, slot)?;
    r.x += send(h, COLUMN_SHIFT, slot, 0) as i32;
    r.y -= send(h, ROW_SHIFT, slot, 0) as i32;
    Some(r)
}

unsafe fn native_hit(h: HWND, p: Point) -> Option<usize> {
    if h.is_invalid() {
        return None;
    }
    let mut info = LVHITTESTINFO {
        pt: POINT { x: p.x, y: p.y },
        ..Default::default()
    };
    usize::try_from(send(h, LVM_HITTEST, 0, &mut info as *mut _ as isize)).ok()
}
unsafe fn slot_bounds(h: HWND, index: usize) -> Option<R> {
    let mut rect = RECT::default();
    (send(h, LVM_GETITEMRECT, index, &mut rect as *mut _ as isize) != 0).then(|| {
        R::new(
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        )
    })
}
unsafe fn copy_label(dst: PWSTR, capacity: i32, text: &str) {
    if dst.is_null() || capacity <= 0 {
        return;
    }
    let buf = std::slice::from_raw_parts_mut(dst.0, capacity as usize);
    let mut n = 0;
    for c in text.encode_utf16().take(buf.len() - 1) {
        buf[n] = c;
        n += 1;
    }
    if n > 0 && (0xd800..=0xdbff).contains(&buf[n - 1]) {
        n -= 1;
    }
    buf[n] = 0;
}

impl FileView {
    pub fn configure(&self, font: &str, renderer: Renderer, animations: bool) {
        let family = if font.trim().is_empty() {
            "Microsoft YaHei UI"
        } else {
            font
        };
        if *self.family.borrow() != family {
            self.family.replace(family.to_owned());
        }
        self.renderer.set(renderer);
        self.animations.set(animations);
    }
    pub fn set_sections(&self, sections: &[(usize, String, bool)]) {
        if self.sections.borrow().as_slice() != sections {
            self.sections.replace(sections.to_vec());
            self.sections_changed.set(true);
        }
    }
    pub fn set_read_only(&self, read_only: bool) {
        self.read_only.set(read_only);
    }
    /// The host rebuilt the page. Scroll and animation frames reuse its projection.
    pub fn page_changed(&self) {
        self.page_dirty.set(true);
    }
    pub fn set_cut(&self, paths: &[PathBuf]) {
        self.cut.replace(paths.iter().cloned().collect());
    }
    fn failed(&self, err: Error) {
        self.failures.set(self.failures.get().saturating_add(1));
        eprintln!("Direct2D unavailable, using native file drawing: {err}");
        unsafe {
            host::signal(host::IMAGES);
        }
    }
    pub fn counters(&self) -> (u64, u32) {
        (self.draws.get(), self.failures.get())
    }
    pub fn backend(&self) -> &'static str {
        self.canvas.borrow().as_ref().map_or(
            if self.failures.get() == 0 {
                "pending"
            } else {
                "native"
            },
            Canvas::backend,
        )
    }

    unsafe fn custom_draw(&self, draw: &NMCUSTOMDRAW) -> Option<LRESULT> {
        match draw.dwDrawStage {
            CDDS_PREPAINT => {
                return Some(LRESULT(
                    (CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT) as isize,
                ))
            }
            CDDS_POSTPAINT => {
                if self.dates.get().extra() > 0 {
                    // The native update region may omit slots shifted up by
                    // a header. Draw the visible slots in display coordinates.
                    let range = self.visible_slots(0, self.area().h);
                    for slot in range {
                        self.draw_tile(draw.hdc, slot);
                    }
                }
                self.overlays(draw.hdc);
                return None;
            }
            CDDS_ITEMPREPAINT => {}
            _ => return None,
        }
        if self.dates.get().extra() > 0 {
            return Some(LRESULT(CDRF_SKIPDEFAULT as isize));
        }
        self.draw_tile(draw.hdc, draw.dwItemSpec)
    }
    unsafe fn draw_tile(&self, dc: HDC, slot: usize) -> Option<LRESULT> {
        let skip = Some(LRESULT(CDRF_SKIPDEFAULT as isize));
        let cut = {
            let data = self.data.try_borrow().ok()?;
            let Some(i) = data.projection.file(slot) else {
                return skip;
            };
            self.cut.borrow().contains(data.paths.get(i)?)
        };
        let h = self.hwnd();
        let rect = self.tile_bounds(slot)?;
        let state = send(
            h,
            LVM_GETITEMSTATE,
            slot,
            (LVIS_SELECTED.0 | LVIS_FOCUSED.0) as isize,
        ) as u32;
        let item = Item {
            selected: state & LVIS_SELECTED.0 != 0,
            focused: state & LVIS_FOCUSED.0 != 0 && GetFocus() == h,
            hot: self.interaction.heat(slot),
            editing: self.edit.borrow().is_some() && state & LVIS_FOCUSED.0 != 0,
            cut,
        };
        let mut canvas = self.canvas.try_borrow_mut().ok()?;
        match canvas.as_mut()?.draw(dc, slot, rect, item) {
            Ok(true) => {
                self.draws.set(self.draws.get().saturating_add(1));
                skip
            }
            Ok(false) => skip,
            Err(e) => {
                *canvas = None;
                self.failed(e);
                None
            }
        }
    }
    pub fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }
    pub fn area(&self) -> R {
        self.area.get()
    }
    pub fn paths_at(&self, indices: &[usize]) -> Vec<PathBuf> {
        let data = self.data.borrow();
        indices
            .iter()
            .filter_map(|&i| {
                data.paths
                    .get(i)
                    .filter(|p| !p.as_os_str().is_empty())
                    .cloned()
            })
            .collect()
    }
    pub fn pop(&self) -> Option<Event> {
        self.events.borrow_mut().pop_front()
    }
    fn discard_stale_input(&self) {
        // An old index or pointer position may now refer to a different file.
        // A completed rename is already tied to its original absolute path.
        self.events.borrow_mut().retain(|event| {
            matches!(event, Event::SelectionError(..))
                || (matches!(event, Event::Rename(..)) && !self.read_only.get())
        });
    }
    unsafe fn push(&self, event: Event) {
        if self.read_only.get() && matches!(event, Event::Rename(..) | Event::Drag(..)) {
            return;
        }
        let mut events = self.events.borrow_mut();
        if matches!(event, Event::Scroll) && matches!(events.back(), Some(Event::Scroll)) {
            return;
        }
        events.push_back(event);
        drop(events);
        host::signal(host::FILES);
    }
    pub unsafe fn create(&self, parent: HWND) -> Result<()> {
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES,
        })
        .ok()?;
        let h = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WC_LISTVIEWW,
            w!("文件"),
            WS_CHILD
                | WS_TABSTOP
                | WS_CLIPSIBLINGS
                | WINDOW_STYLE(
                    LVS_ICON
                        | LVS_AUTOARRANGE
                        | LVS_OWNERDATA
                        | LVS_SHOWSELALWAYS
                        | LVS_SHAREIMAGELISTS
                        | LVS_EDITLABELS,
                ),
            0,
            0,
            1,
            1,
            Some(parent),
            None,
            Some(host::module()?),
            None,
        )?;
        self.hwnd.set(h);
        SetWindowSubclass(h, Some(input::subclass), 1, self as *const _ as usize).ok()?;
        // Keep the default control usable if Windows has disabled visual styles.
        let _ = SetWindowTheme(h, w!("Explorer"), PCWSTR::null());
        let flags = LVS_EX_DOUBLEBUFFER
            | LVS_EX_TRANSPARENTBKGND
            | LVS_EX_TRANSPARENTSHADOWTEXT
            | LVS_EX_INFOTIP;
        send(
            h,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            flags as usize,
            flags as isize,
        );
        send(h, LVM_SETTEXTCOLOR, 0, 0xffffff);
        send(h, LVM_SETTEXTBKCOLOR, 0, -1);
        Ok(())
    }
    pub unsafe fn notify(&self, l: LPARAM) -> Option<LRESULT> {
        if l.0 == 0 || self.hwnd().is_invalid() {
            return None;
        }
        let hdr = &*(l.0 as *const NMHDR);
        if hdr.hwndFrom != self.hwnd() {
            return None;
        }
        if self.dates.get().extra() > 0
            && matches!(
                hdr.code,
                LVN_ITEMCHANGED | LVN_ODSTATECHANGED | LVN_BEGINLABELEDITW | LVN_ENDLABELEDITW
            )
            && !self.restoring.get()
        {
            let _ = InvalidateRect(Some(self.hwnd()), None, false);
        }
        match hdr.code {
            NM_CUSTOMDRAW => return self.custom_draw(&*(l.0 as *const NMCUSTOMDRAW)),
            LVN_ITEMCHANGED => {
                let event = &*(l.0 as *const NMLISTVIEW);
                self.state_changed(event.iItem, event.iItem, event.uOldState, event.uNewState);
            }
            LVN_ODSTATECHANGED => {
                let event = &*(l.0 as *const NMLVODSTATECHANGE);
                self.state_changed(event.iFrom, event.iTo, event.uOldState.0, event.uNewState.0);
            }
            LVN_GETINFOTIPW => {
                let tip = &mut *(l.0 as *mut NMLVGETINFOTIPW);
                let data = self.data.borrow();
                if let Some(index) = data.projection.file(tip.iItem as usize) {
                    copy_label(tip.pszText, tip.cchTextMax, &filename(&data.paths[index]));
                }
            }
            LVN_GETDISPINFOW => {
                let item = &mut (*(l.0 as *mut NMLVDISPINFOW)).item;
                let slot = item.iItem as usize;
                let data = self.data.borrow();
                let index = data.projection.file(slot);
                if item.mask.contains(LVIF_TEXT) {
                    if let Some(index) = index.filter(|_| data.labels) {
                        let mut labels = data.hit_labels.borrow_mut();
                        let text = labels
                            .entry(slot)
                            .or_insert_with(|| self.hit_label(filename(&data.paths[index])));
                        copy_label(item.pszText, item.cchTextMax, text);
                    } else {
                        copy_label(item.pszText, item.cchTextMax, "");
                    }
                }
                if item.mask.contains(LVIF_IMAGE) {
                    item.iImage = slot
                        .checked_sub(data.first)
                        .and_then(|i| data.images.get(i))
                        .map_or(0, |v| v.1);
                }
            }
            LVN_BEGINLABELEDITW => {
                if self.read_only.get() {
                    return Some(LRESULT(1));
                }
                let slot = (*(l.0 as *const NMLVDISPINFOW)).item.iItem as usize;
                let data = self.data.borrow();
                let Some(index) = data.projection.file(slot).filter(|_| data.labels) else {
                    return Some(LRESULT(1));
                };
                let path = data.paths[index].clone();
                drop(data);
                let proof = self.edit_proof(path);
                let proof = match proof {
                    Ok(proof) => proof,
                    Err(e) => {
                        if e.kind() != std::io::ErrorKind::WouldBlock {
                            self.clear();
                        }
                        self.push(Event::SelectionError(e.to_string()));
                        return Some(LRESULT(1));
                    }
                };
                let edit = HWND(send(self.hwnd(), LVM_GETEDITCONTROL, 0, 0) as _);
                if edit.is_invalid()
                    || SetWindowTextW(edit, &HSTRING::from(filename(&proof.path))).is_err()
                {
                    return Some(LRESULT(1));
                }
                self.place_editor(edit, slot);
                self.edit.replace(Some(proof));
            }
            LVN_ENDLABELEDITW => {
                let item = &(*(l.0 as *const NMLVDISPINFOW)).item;
                if let Some(proof) = self.edit.borrow_mut().take() {
                    if !item.pszText.is_null() {
                        let name = item.pszText.to_string().unwrap_or_default();
                        if !name.is_empty() && name != filename(&proof.path) {
                            self.push(Event::Rename(proof, name))
                        }
                    }
                }
                // The file operation is deferred. Never show an unconfirmed name.
            }
            LVN_BEGINDRAG | LVN_BEGINRDRAG => {
                let v = &*(l.0 as *const NMLISTVIEW);
                if let Some(index) = self.data.borrow().projection.file(v.iItem as usize) {
                    let right = hdr.code == LVN_BEGINRDRAG;
                    let origin = self
                        .pressed_at(right)
                        .unwrap_or_else(|| self.action_point(v.ptAction));
                    self.push(Event::Drag(index, origin, right));
                }
            }
            NM_RCLICK => {
                let v = &*(l.0 as *const NMITEMACTIVATE);
                self.push(Event::Menu(
                    self.pressed_at(true)
                        .unwrap_or_else(|| self.action_point(v.ptAction)),
                ));
                return Some(LRESULT(1));
            }
            LVN_ENDSCROLL => {
                self.scrolled();
                self.push(Event::Scroll);
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
    pub unsafe fn selected(&self) -> Vec<usize> {
        let mut selected = vec![];
        let mut previous = usize::MAX;
        while let Ok(slot) = usize::try_from(send(
            self.hwnd(),
            LVM_GETNEXTITEM,
            previous,
            LVNI_SELECTED as isize,
        )) {
            let data = self.data.borrow();
            if slot == previous || slot >= data.projection.len() {
                break;
            }
            if let Some(index) = data.projection.file(slot) {
                selected.push(index);
            }
            previous = slot;
        }
        selected.sort_unstable();
        selected
    }
    unsafe fn focused_slot(&self) -> Option<usize> {
        usize::try_from(send(
            self.hwnd(),
            LVM_GETNEXTITEM,
            usize::MAX,
            LVNI_FOCUSED as isize,
        ))
        .ok()
    }
    pub unsafe fn focused(&self) -> Option<usize> {
        let slot = self.focused_slot()?;
        self.data.borrow().projection.file(slot)
    }
    unsafe fn set_state(&self, slot: usize, state: u32, mask: u32) {
        let item = LVITEMW {
            state: LIST_VIEW_ITEM_STATE_FLAGS(state),
            stateMask: LIST_VIEW_ITEM_STATE_FLAGS(mask),
            ..Default::default()
        };
        send(
            self.hwnd(),
            LVM_SETITEMSTATE,
            slot,
            &item as *const _ as isize,
        );
    }
    pub unsafe fn restore_file(&self, path: &Path) -> bool {
        let slot = {
            let data = self.data.borrow();
            let Some(i) = data
                .paths
                .iter()
                .position(|p| p == path && !p.as_os_str().is_empty())
            else {
                return false;
            };
            let Some(slot) = data.projection.slot(i) else {
                return false;
            };
            slot
        };
        self.clear();
        let state = LVIS_SELECTED.0 | LVIS_FOCUSED.0;
        self.set_state(slot, state, state);
        self.state_changed(slot as i32, slot as i32, 0, state);
        send(self.hwnd(), LVM_SETSELECTIONMARK, 0, slot as isize);
        self.reveal(slot);
        true
    }
    pub unsafe fn edit_label(&self, index: usize, folder: bool) {
        if self.read_only.get() {
            return;
        }
        let slot = self.data.borrow().projection.slot(index);
        if let Some(slot) = slot.filter(|_| self.data.borrow().labels) {
            let _ = SetFocus(Some(self.hwnd()));
            self.reveal(slot);
            let edit = HWND(send(self.hwnd(), LVM_EDITLABELW, slot, 0) as _);
            if !edit.is_invalid() && !folder {
                let path = self.edit.borrow().as_ref().map(|edit| edit.path.clone());
                if let Some(path) = path {
                    let label = filename(&path);
                    let end = std::path::Path::new(&label)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&label)
                        .encode_utf16()
                        .count();
                    send(edit, 0xb1, 0, end as isize); // EM_SETSEL
                }
            }
        }
    }
    // With owner data the control can send a null label even on Enter.
    // Read the active Edit before closing it and dispatch a single Shell operation.
    pub unsafe fn commit_edit(&self, edit: HWND) -> bool {
        if self.edit.borrow().is_none()
            || send(self.hwnd(), LVM_GETEDITCONTROL, 0, 0) != edit.0 as isize
        {
            return false;
        }
        let mut buf = vec![0; GetWindowTextLengthW(edit) as usize + 1];
        let n = GetWindowTextW(edit, &mut buf) as usize;
        let proof = self.edit.borrow_mut().take();
        send(self.hwnd(), LVM_CANCELEDITLABEL, 0, 0);
        let _ = SetFocus(Some(self.hwnd()));
        if let (Some(proof), Ok(name)) = (proof, String::from_utf16(&buf[..n])) {
            if !name.is_empty() && name != filename(&proof.path) {
                self.push(Event::Rename(proof, name));
            }
        }
        true
    }
    pub unsafe fn select_all(&self) {
        self.restoring.set(true);
        self.set_state(usize::MAX, LVIS_SELECTED.0, LVIS_SELECTED.0);
        self.restoring.set(false);
        self.state_changed(-1, -1, 0, LVIS_SELECTED.0);
    }
    pub unsafe fn clear(&self) {
        self.selection.take();
        self.set_state(usize::MAX, 0, LVIS_FOCUSED.0 | LVIS_SELECTED.0);
    }
    pub unsafe fn scroll_to(&self, px: i32) {
        let delta = px.max(0) - self.scroll_offset();
        if delta != 0 {
            send(self.hwnd(), LVM_SCROLL, 0, delta as isize);
        }
    }
    pub unsafe fn scroll_y(&self) -> usize {
        self.scroll_offset() as usize
    }
    pub unsafe fn wheel(&self, steps: i32) {
        if self.area().h > 0 {
            send(
                self.hwnd(),
                WM_MOUSEWHEEL,
                ((steps * 120) as u16 as usize) << 16,
                0,
            );
        }
    }
    pub unsafe fn scroll_offset(&self) -> i32 {
        let mut origin = POINT::default();
        send(
            self.hwnd(),
            LVM_GETORIGIN,
            0,
            &mut origin as *mut _ as isize,
        );
        origin.y.max(0)
    }
    pub unsafe fn print(&self, dc: HDC) {
        let r = self.area();
        if r.h <= 0 {
            return;
        }
        let saved = SaveDC(dc);
        let _ = SetViewportOrgEx(dc, r.x, r.y, None);
        IntersectClipRect(dc, 0, 0, r.w, r.h);
        send(
            self.hwnd(),
            WM_PRINT,
            dc.0 as usize,
            (PRF_CLIENT | PRF_ERASEBKGND) as isize,
        );
        let _ = RestoreDC(dc, saved);
    }
    unsafe fn install_theme(&self, metrics: Metrics, style: crate::settings::Style) -> Result<()> {
        let h = self.hwnd();
        let theme = Theme {
            dpi: metrics.dpi,
            width: metrics.width,
            height: metrics.paint_height(),
            side: metrics.side,
            compact: metrics.compact,
            font: self.family.borrow().clone(),
            size: style.label_size,
            rgb: style.label_color,
            shadow: style.label_shadow,
            renderer: self.renderer.get(),
        };
        let old = self.metrics.get();
        if old == metrics && self.theme.borrow().as_ref() == Some(&theme) {
            return Ok(());
        }
        // WM_SETFONT and LVM_SETVIEW can synchronously ask for new labels.
        self.metrics.set(metrics);
        self.data.borrow_mut().hit_labels.get_mut().clear();
        if old.dpi != metrics.dpi
            || self
                .theme
                .borrow()
                .as_ref()
                .is_none_or(|t| t.font != theme.font || t.size != theme.size)
        {
            let mut font = LOGFONTW {
                lfHeight: -scale(theme.size, theme.dpi),
                lfWeight: 400,
                lfCharSet: DEFAULT_CHARSET,
                lfQuality: CLEARTYPE_QUALITY,
                ..Default::default()
            };
            for (dst, src) in font
                .lfFaceName
                .iter_mut()
                .take(31)
                .zip(theme.font.encode_utf16())
            {
                *dst = src;
            }
            let f = CreateFontIndirectW(&font);
            if !f.is_invalid() {
                let previous = self.font.replace(f);
                send(h, WM_SETFONT, f.0 as usize, 0);
                if !previous.is_invalid() {
                    let _ = DeleteObject(previous.into());
                }
            }
        }
        if old.side != metrics.side
            || old.compact != metrics.compact
            || (metrics.compact && old.height != metrics.height)
        {
            let side = metrics.image_size();
            let list = ImageList_Create(side, side, ILC_COLOR32, 1, 4);
            if list.0 == 0 {
                return Err(Error::from(E_FAIL));
            }
            self.data.borrow_mut().images.clear();
            if old.compact != metrics.compact {
                send(h, LVM_SETIMAGELIST, old.list_kind(), 0);
                send(
                    h,
                    LVM_SETVIEW,
                    if metrics.compact {
                        LV_VIEW_SMALLICON
                    } else {
                        LV_VIEW_ICON
                    } as usize,
                    0,
                );
            }
            send(h, LVM_SETIMAGELIST, metrics.list_kind(), list.0);
            let previous = self.list.replace(list);
            if previous.0 != 0 {
                let _ = ImageList_Destroy(Some(previous));
            }
        }
        if metrics.compact {
            send(h, LVM_SETCOLUMNWIDTH, 0, metrics.width as isize);
        } else {
            send(
                h,
                LVM_SETICONSPACING,
                0,
                (metrics.width | (metrics.height << 16)) as isize,
            );
        }
        let reused = self
            .canvas
            .borrow_mut()
            .as_mut()
            .is_some_and(|c| c.reflow(&theme).unwrap_or(false));
        if !reused {
            let canvas = Canvas::new(theme.clone()).map_err(|e| self.failed(e)).ok();
            self.canvas.replace(canvas);
        }
        self.theme.replace(Some(theme));
        Ok(())
    }

    pub unsafe fn sync(
        &self,
        grid: &Grid,
        group: &crate::model::Group,
        style: crate::settings::Style,
        catalog: &mut Catalog,
        visible: &mut HashSet<(PathBuf, i32)>,
        scroll: usize,
    ) -> Result<()> {
        let h = self.hwnd();
        let area = grid.area;
        let content = &group.current().content;
        let files = catalog.files(content);
        if grid.folded || files.is_empty() || area.h <= 0 || area.w <= 0 {
            self.cancel_interaction();
            self.canvas.replace(None);
            self.theme.replace(None);
            if self.area.replace(R::default()).h != 0 {
                let _ = ShowWindow(h, SW_HIDE);
            }
            if files.is_empty() && !self.data.borrow().paths.is_empty() {
                self.clear();
                self.data.replace(Data::default());
                send(h, LVM_SETITEMCOUNT, 0, 0);
            }
            self.discard_stale_input();
            return Ok(());
        }
        let metrics = Metrics::new(grid, style, group.current().compact);
        let size = metrics.side;
        let switched = self.tab.replace(group.active) != group.active;
        let sections_changed = self.sections_changed.replace(false);
        let rebuilt = self.page_dirty.replace(false);
        let page_changed = switched
            || self.data.borrow().paths.len() != files.len()
            || (rebuilt && self.data.borrow().paths != files);
        // In the ordinary large-icon grid the native index *is* the file
        // index at every column count. Only section gaps and vertical lists
        // need new mappings when the number of columns changes.
        let old = self.metrics.get();
        let changed = page_changed
            || sections_changed
            || (old.columns != metrics.columns
                && (metrics.compact || !self.sections.borrow().is_empty()))
            || old.compact != metrics.compact;
        let selection = if changed && !switched {
            let selected = self
                .paths_at(&self.selected())
                .into_iter()
                .collect::<HashSet<_>>();
            let focus = self
                .focused()
                .and_then(|i| self.data.borrow().paths.get(i).cloned());
            Some((selected, focus))
        } else {
            None
        };
        if changed {
            self.cancel_interaction();
            send(h, LVM_CANCELEDITLABEL, 0, 0);
            if switched {
                self.selection.take();
            } else if rebuilt {
                self.keep_selection(files);
            }
            self.restoring.set(true);
            self.set_state(usize::MAX, 0, LVIS_FOCUSED.0 | LVIS_SELECTED.0);
            self.restoring.set(false);
            self.discard_stale_input();
            let mut data = self.data.borrow_mut();
            if page_changed {
                data.paths = files.to_vec();
            }
            data.projection = Projection::new(files.len(), metrics, &self.sections.borrow());
            data.images.clear();
            data.hit_labels.get_mut().clear();
        }
        if (rebuilt || page_changed) && !switched {
            self.recheck();
        }
        let labels_changed = self.data.borrow().labels != style.labels;
        self.data.borrow_mut().labels = style.labels;
        let hidden = self.area.get().h == 0;
        let resized = metrics != self.metrics.get();
        let dpi_changed = metrics.dpi != self.metrics.get().dpi;
        let area_changed = self.area.replace(area) != area;
        self.install_theme(metrics, style)?;
        let dates = if self.canvas.borrow().is_some() {
            DateRows::new(
                metrics,
                &self.data.borrow().projection,
                &self.sections.borrow(),
            )
        } else {
            DateRows::default()
        };
        let extra = dates.extra();
        let height_changed = self.dates.replace(dates).extra() != extra;
        if area_changed || dpi_changed || height_changed {
            // Comctl32 reserves the system scrollbar even if WM_NCPAINT is
            // suppressed. Keep that gutter outside the clipped file area.
            let gutter = GetSystemMetricsForDpi(SM_CXVSCROLL, GetDpiForWindow(h));
            // The native scroll limit uses the last label's text bounds.
            // Leave room below its two-line selection border at the bottom.
            let trailing = extra.min(scale(10, metrics.dpi));
            SetWindowPos(
                h,
                None,
                area.x,
                area.y,
                area.w + gutter,
                area.h + extra - trailing,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW | SWP_NOREDRAW | SWP_NOCOPYBITS,
            )?;
            let region = CreateRectRgn(0, 0, area.w, area.h);
            if region.is_invalid() || SetWindowRgn(h, Some(region), false) == 0 {
                if !region.is_invalid() {
                    let _ = DeleteObject(region.into());
                }
                return Err(Error::from_thread());
            }
        }
        let count = self.data.borrow().projection.len();
        if changed || (resized && metrics.compact) {
            // The small-icon control caches its wrapping after an image list
            // or column width change, even when the number of columns is equal.
            self.restoring.set(true);
            send(h, LVM_SETITEMCOUNT, count, 0);
            if let Some((selected, focus)) = selection {
                for (index, path) in files.iter().enumerate() {
                    let mut state = 0;
                    if selected.contains(path) {
                        state |= LVIS_SELECTED.0;
                    }
                    if focus.as_ref() == Some(path) {
                        state |= LVIS_FOCUSED.0;
                    }
                    if state != 0 {
                        let slot = self.data.borrow().projection.slot(index);
                        if let Some(slot) = slot {
                            self.set_state(slot, state, state);
                            if state & LVIS_FOCUSED.0 != 0 {
                                send(h, LVM_SETSELECTIONMARK, 0, slot as isize);
                            }
                        }
                    }
                }
            }
            self.restoring.set(false);
        }
        if changed || hidden {
            self.scroll_to(scroll.min(i32::MAX as usize) as i32);
        }
        // Both projections use uniform rows. Query the native scroll origin
        // once: even offscreen LVM_GETITEMRECT calls can force comctl32 to
        // request and measure labels that will never be drawn.
        let range = self.visible_slots(0, area.h);
        let (first, end) = (range.start, range.end);
        if let Some(c) = self.canvas.borrow_mut().as_mut() {
            c.begin_range(first, end, changed || labels_changed);
        }
        let list = self.list.get();
        let direct = self.canvas.borrow().is_some();
        // One transparent entry provides native hit testing, label editing and
        // row metrics. Only the fallback path needs real GDI copies of icons.
        if direct && ImageList_GetImageCount(list) == 0 {
            let placeholder = Image::list_bitmap(None, metrics.image_size())?;
            if ImageList_Add(list, placeholder.0, None) < 0 {
                return Err(Error::from(E_FAIL));
            }
        }
        let mut images = if direct {
            Vec::new()
        } else {
            Vec::with_capacity(end - first)
        };
        // The native fallback uses a ring of image-list slots. Keep overlapping
        // indices on their existing bitmaps when scrolling in either direction.
        let allocated = ImageList_GetImageCount(list).max(0) as usize;
        let capacity = allocated.max(end - first);
        let origin = if capacity > allocated {
            first
        } else {
            self.data.borrow().image_origin
        };
        for i in first..end {
            let data = self.data.borrow();
            let path = data
                .projection
                .file(i)
                .and_then(|index| data.paths.get(index));
            let (icon, preview) = path.map_or((None, false), |p| {
                visible.insert((p.clone(), size));
                catalog.icon_at_size(p, size, old.side)
            });
            let key = icon.map_or(0, |im| std::rc::Rc::as_ptr(im) as usize);
            let slot = ((i + capacity - origin % capacity) % capacity) as i32;
            let cached = i
                .checked_sub(data.first)
                .and_then(|index| data.images.get(index))
                == Some(&(key, slot));
            {
                let mut canvas = self.canvas.borrow_mut();
                if let Some(c) = canvas.as_mut() {
                    if let Err(err) = c.prepare(i - first, icon, preview, || {
                        path.filter(|_| style.labels).map(|p| filename(p))
                    }) {
                        *canvas = None;
                        self.failed(err);
                    }
                }
            }
            drop(data);
            if direct {
                continue;
            }
            if !cached {
                let source = icon.map(|bitmap| Image::from_pixels(bitmap)).transpose()?;
                let bitmap = Image::list_bitmap(source.as_ref(), metrics.image_size())?;
                if slot as usize >= allocated {
                    if ImageList_Add(list, bitmap.0, None) < 0 {
                        return Err(Error::from(E_FAIL));
                    }
                } else {
                    ImageList_Replace(list, slot, bitmap.0, None).ok()?;
                }
            }
            images.push((key, slot));
        }
        {
            let mut data = self.data.borrow_mut();
            data.hit_labels
                .get_mut()
                .retain(|&slot, _| (first..end).contains(&slot));
            data.first = first;
            data.image_origin = origin;
            data.images = images;
        }
        let _ = InvalidateRect(Some(h), None, false);
        Ok(())
    }
}
impl Drop for FileView {
    fn drop(&mut self) {
        unsafe {
            let _ = RemoveWindowSubclass(self.hwnd(), Some(input::subclass), 1);
            let list = self.list.get();
            if list.0 != 0 {
                let _ = ImageList_Destroy(Some(list));
            }
            let dc = self.measure_dc.get();
            if !dc.is_invalid() {
                let _ = DeleteDC(dc);
            }
            let font = self.font.get();
            if !font.is_invalid() {
                let _ = DeleteObject(font.into());
            }
        }
    }
}
