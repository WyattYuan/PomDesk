use super::*;
use std::time::Instant;

const FRAME: usize = 0x504f4d;
const IDLE: usize = FRAME + 1;
const PAN: usize = FRAME + 2;

#[derive(Default)]
pub(super) struct Interaction {
    blank_press: Cell<bool>,
    press: Cell<Option<(Point, bool)>>,
    hot: Cell<Option<usize>>,
    fade: Cell<Option<(Option<usize>, Instant)>>,
    scroll: Cell<Option<(Instant, Instant)>>,
    near: Cell<bool>,
    arrows: [RefCell<Option<Image>>; 2],
    gesture: RefCell<Option<Gesture>>,
}

impl Interaction {
    pub fn heat(&self, slot: usize) -> u8 {
        let (old, level) = self.fade.get().map_or((None, 255), |(old, start)| {
            (old, (start.elapsed().as_secs_f32() * 2550.) as u8)
        });
        if self.hot.get() == Some(slot) {
            level
        } else if old == Some(slot) {
            255 - level
        } else {
            0
        }
    }
}

enum Gesture {
    Thumb(i32),
    BoxSelect {
        anchor: Point,
        cursor: Point,
        toggle: bool,
        extend: bool,
        initial: HashSet<usize>,
        origins: Selection,
        selected: HashSet<usize>,
    },
}

struct Scroll {
    thumb: R,
    max: i32,
    travel: i32,
}

impl FileView {
    // The list accepts only an integer pitch. The painted columns also share
    // the leftover device pixels. Translate both input and Shell coordinates.
    fn shift(&self, slot: usize) -> i32 {
        let columns = self.metrics.get().columns.max(1);
        (slot % columns) as i32 * (self.area().w % columns as i32) / columns as i32
    }

    unsafe fn control_point(&self, mut p: Point) -> Point {
        let w = self.area().w;
        let m = self.metrics.get();
        if (0..w).contains(&p.x) && m.columns > 0 {
            let col = ((p.x + 1) * m.columns as i32 - 1) / w;
            p.x = (p.x - self.shift(col as usize)).min((col + 1) * m.width - 1);
        }
        let dates = self.dates.get();
        if dates.extra() > 0 {
            let top = self.scroll_offset();
            p.y = dates.native(p.y + top) - top;
        }
        p
    }

    // Comctl32 compares button-down with screen-space mouse samples. When the
    // same item owns both points, never feed layout rounding into DragDetect.
    pub(crate) unsafe fn press_point(&self, p: Point) -> Point {
        let mapped = self.control_point(p);
        if mapped != p && native_hit(self.hwnd(), p) == native_hit(self.hwnd(), mapped) {
            p
        } else {
            mapped
        }
    }

    pub(super) fn pressed_at(&self, right: bool) -> Option<Point> {
        self.interaction
            .press
            .get()
            .filter(|(_, r)| *r == right)
            .map(|(p, _)| self.area().to_screen(p))
    }

    pub(super) unsafe fn action_point(&self, pt: POINT) -> Point {
        let mut p = host::point(pt);
        let width = self.metrics.get().width.max(1);
        p.x += self.shift((p.x.max(0) / width) as usize);
        let dates = self.dates.get();
        if dates.extra() > 0 {
            let top = self.scroll_offset();
            p.y = dates.display(p.y + top) - top;
        }
        self.area().to_screen(p)
    }

    pub(super) unsafe fn visible_slots(&self, y: i32, bottom: i32) -> std::ops::Range<usize> {
        let count = self.data.borrow().projection.len();
        self.dates
            .get()
            .range(self.metrics.get(), count, self.scroll_offset(), y, bottom)
    }

    pub(super) unsafe fn reveal(&self, slot: usize) {
        if self.dates.get().extra() == 0 {
            send(self.hwnd(), LVM_ENSUREVISIBLE, slot, 0);
            return;
        }
        if let Some(r) = self.tile_bounds(slot) {
            let delta = if r.y < 0 {
                r.y
            } else {
                (r.bottom() - self.area().h).max(0)
            };
            if delta != 0 {
                self.scroll_to(self.scroll_offset() + delta);
            }
        }
    }

    pub(super) unsafe fn place_editor(&self, edit: HWND, slot: usize) {
        if self.dates.get().extra() == 0 {
            return;
        }
        let Some(r) = self.tile_bounds(slot) else {
            return;
        };
        let m = self.metrics.get();
        let top = (r.y + m.side + scale(2, m.dpi)).max(0);
        let mut rect = RECT::default();
        if GetWindowRect(edit, &mut rect).is_err() {
            return;
        }
        let mut p = POINT {
            x: rect.left,
            y: rect.top,
        };
        if !ScreenToClient(self.hwnd(), &mut p).as_bool() {
            return;
        }
        // Comctl32 may resize the child again as the name grows. Keep the
        // projected top edge, while leaving text, sizing and IME to Edit.
        let _ = SetWindowSubclass(edit, Some(date_editor), 1, top as usize);
        let _ = SetWindowPos(
            edit,
            None,
            p.x,
            top,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }

    pub(super) unsafe fn tile_bounds(&self, slot: usize) -> Option<R> {
        let mut r = slot_bounds(self.hwnd(), slot)?;
        let m = self.metrics.get();
        if m.columns == 0 {
            return None;
        }
        let col = (slot % m.columns) as i32;
        r.x = col * m.width + self.shift(slot);
        r.w = m.width;
        r.y -= self.dates.get().shift(slot, m.columns);
        r.h = m.paint_height();
        Some(r)
    }

    pub(super) unsafe fn hit_slot(&self, p: Point) -> Option<usize> {
        if self.thumb_zone(p) {
            return None;
        }
        native_hit(self.hwnd(), self.control_point(p))
    }

    pub unsafe fn section_at(&self, p: Point) -> Option<usize> {
        let area = self.area();
        if p.x < 0 || p.x >= area.w || p.y < 0 || p.y >= area.h {
            return None;
        }
        for (index, _, _) in self.sections.borrow().iter() {
            let slot = self.data.borrow().projection.slot(*index)?;
            let r = self.tile_bounds(slot)?;
            if p.y >= r.y && p.y < r.y + self.dates.get().header_height(self.metrics.get().height) {
                return Some(*index);
            }
        }
        None
    }

    pub fn manipulating(&self) -> bool {
        self.interaction.gesture.borrow().is_some()
    }

    pub unsafe fn double_blank(&self, p: Point) -> bool {
        self.interaction.blank_press.replace(false)
            && !self.thumb_zone(p)
            && self.section_at(p).is_none()
            && hit(self.hwnd(), p).is_none()
    }

    // Let comctl32 keep the Ctrl/Shift anchor. Repeat arrow navigation only
    // while focus sits on a padded slot or a full-width heading row.
    unsafe fn navigate(&self, w: WPARAM, l: LPARAM) -> LRESULT {
        let h = self.hwnd();
        let prior = self.focused_slot();
        let result = DefSubclassProc(h, WM_KEYDOWN, w, l);
        let key = VIRTUAL_KEY(w.0 as u16);
        let step = match key {
            VK_HOME | VK_NEXT => VK_DOWN,
            VK_END | VK_PRIOR => VK_UP,
            other => other,
        };
        let mut current = self.focused_slot();
        while let Some(slot) = current {
            if self.data.borrow().projection.file(slot).is_some() {
                if self.dates.get().extra() > 0 {
                    self.reveal(slot);
                }
                return result;
            }
            DefSubclassProc(h, WM_KEYDOWN, WPARAM(step.0 as usize), l);
            current = self.focused_slot();
            if current == Some(slot) {
                break;
            }
        }
        if let Some(slot) = prior {
            let select = GetKeyState(VK_CONTROL.0 as i32) >= 0;
            let state = LVIS_FOCUSED.0 | if select { LVIS_SELECTED.0 } else { 0 };
            self.set_state(slot, state, state);
            self.reveal(slot);
        }
        result
    }

    pub unsafe fn hover(&self, point: Option<Point>) {
        let input = &self.interaction;
        if self.manipulating() {
            return;
        }
        let near = point.is_some_and(|p| self.thumb_zone(p));
        if input.near.replace(near) != near {
            self.show_bar();
        }
        let next = point
            .and_then(|p| self.hit_slot(p))
            .filter(|&slot| self.data.borrow().projection.file(slot).is_some());
        let old = input.hot.replace(next);
        if old != next {
            let h = self.hwnd();
            if self.animations.get() && IsWindowVisible(h).as_bool() {
                input.fade.set(Some((old, Instant::now())));
                SetTimer(Some(h), FRAME, 16, None);
            } else {
                input.fade.set(None);
            }
            let _ = InvalidateRect(Some(h), None, false);
        }
    }

    unsafe fn scroll(&self) -> Option<Scroll> {
        let mut info = SCROLLINFO {
            cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
            fMask: SIF_ALL,
            ..Default::default()
        };
        GetScrollInfo(self.hwnd(), SB_VERT, &mut info).ok()?;
        let max = info.nMax - info.nPage as i32 + 1;
        let area = self.area();
        let d = |n| scale(n, self.metrics.get().dpi);
        if max <= 0 || area.h <= d(20) || info.nPage == 0 {
            return None;
        }
        let h = ((area.h as f64 * area.h as f64 / (max + area.h) as f64).round() as i32)
            .clamp(d(18), area.h - 1);
        let travel = area.h - h;
        let y = (travel as f64 * info.nPos as f64 / max as f64).round() as i32;
        let w = d(if self.interaction.near.get() { 7 } else { 3 }).max(1);
        Some(Scroll {
            thumb: R::new(area.w - w, y, w, h),
            max,
            travel,
        })
    }

    unsafe fn thumb_zone(&self, p: Point) -> bool {
        let area = self.area();
        p.x >= area.w - scale(10, self.metrics.get().dpi)
            && p.x < area.w
            && p.y >= 0
            && p.y < area.h
            && self.scroll().is_some()
    }

    unsafe fn show_bar(&self) {
        let h = self.hwnd();
        let input = &self.interaction;
        let now = Instant::now();
        let start = input.scroll.get().map_or(now, |(start, _)| start);
        input.scroll.set(Some((start, now)));
        if self.animations.get()
            && IsWindowVisible(h).as_bool()
            && start.elapsed().as_millis() < 150
        {
            SetTimer(Some(h), FRAME, 16, None);
        }
        if !input.near.get() {
            SetTimer(Some(h), IDLE, 800, None);
        }
        let _ = InvalidateRect(Some(h), None, false);
    }

    pub(super) unsafe fn scrolled(&self) {
        self.interaction.hot.set(None);
        self.interaction.fade.set(None);
        self.show_bar();
    }

    unsafe fn tick(&self, id: usize) {
        let h = self.hwnd();
        let input = &self.interaction;
        if id == IDLE {
            let _ = KillTimer(Some(h), IDLE);
        }
        let mut again = false;
        if let Some((_, start)) = input.fade.get() {
            if start.elapsed().as_millis() >= 100 {
                input.fade.set(None);
            } else {
                again = true;
            }
        }
        if let Some((start, last)) = input.scroll.get() {
            let moving = self.animations.get() && IsWindowVisible(h).as_bool();
            let idle = last.elapsed().as_millis();
            if !input.near.get() && idle >= 800 {
                if !moving || idle >= 950 {
                    input.scroll.set(None);
                } else {
                    again = true;
                }
            } else if id == IDLE && !input.near.get() {
                SetTimer(Some(h), IDLE, 800 - idle as u32, None);
            } else if moving && start.elapsed().as_millis() < 150 {
                again = true;
            }
        }
        if again {
            SetTimer(Some(h), FRAME, 16, None);
        } else {
            let _ = KillTimer(Some(h), FRAME);
        }
        let _ = InvalidateRect(Some(h), None, false);
    }

    unsafe fn begin_drag(&self, p: Point, keys: usize) -> bool {
        self.interaction.blank_press.set(false);
        if self.thumb_zone(p) {
            if let Some(scroll) = self.scroll() {
                self.interaction.near.set(true);
                let grab = if (scroll.thumb.y..scroll.thumb.bottom()).contains(&p.y) {
                    p.y - scroll.thumb.y
                } else {
                    scroll.thumb.h / 2
                };
                self.interaction.gesture.replace(Some(Gesture::Thumb(grab)));
                SetCapture(self.hwnd());
                self.show_bar();
                self.drag(p);
                return true;
            }
        }
        if let Some(index) = self.section_at(p) {
            self.push(Event::ToggleSection(index));
            return true;
        }
        if hit(self.hwnd(), p).is_some() {
            return false;
        }
        self.interaction.blank_press.set(true);
        let initial: HashSet<_> = self.selected().into_iter().collect();
        let origins = self.selection.borrow().clone();
        let toggle = keys & 8 != 0;
        let extend = keys & 4 != 0;
        let selected = if !toggle && !extend {
            self.clear();
            HashSet::new()
        } else {
            initial.clone()
        };
        self.interaction.gesture.replace(Some(Gesture::BoxSelect {
            anchor: Point::new(p.x, p.y + self.scroll_offset()),
            cursor: p,
            toggle,
            extend,
            initial,
            origins,
            selected,
        }));
        SetCapture(self.hwnd());
        true
    }

    unsafe fn drag(&self, p: Point) {
        let Some(mut gesture) = self.interaction.gesture.take() else {
            return;
        };
        let h = self.hwnd();
        match &mut gesture {
            Gesture::Thumb(grab) => {
                if let Some(scroll) = self.scroll() {
                    let y = (p.y - *grab).clamp(0, scroll.travel);
                    self.scroll_to(
                        (y as f64 * scroll.max as f64 / scroll.travel as f64).round() as i32,
                    );
                }
            }
            Gesture::BoxSelect {
                anchor,
                cursor,
                toggle,
                extend,
                initial,
                selected,
                ..
            } => {
                *cursor = p;
                let area = self.area();
                let edge = scale(14, self.metrics.get().dpi);
                if p.y < edge || p.y >= area.h - edge {
                    SetTimer(Some(h), PAN, 35, None);
                } else {
                    let _ = KillTimer(Some(h), PAN);
                }
                let offset = self.scroll_offset();
                let rect = marquee(*anchor, p, offset);
                let mut next = if *toggle || *extend {
                    initial.clone()
                } else {
                    HashSet::new()
                };
                for slot in self.visible_slots(rect.y, rect.bottom()) {
                    let Some(index) = self.data.borrow().projection.file(slot) else {
                        continue;
                    };
                    let Some(mut r) = slot_bounds(h, slot) else {
                        continue;
                    };
                    r.x += self.shift(slot);
                    r.y -= self.dates.get().shift(slot, self.metrics.get().columns);
                    if r.x < rect.right()
                        && r.right() > rect.x
                        && r.bottom() > rect.y
                        && r.y < rect.bottom()
                        && (!*toggle || !next.remove(&index))
                    {
                        next.insert(index);
                    }
                }
                for &index in selected.symmetric_difference(&next) {
                    let slot = self.data.borrow().projection.slot(index);
                    if let Some(slot) = slot {
                        self.set_state(
                            slot,
                            if next.contains(&index) {
                                LVIS_SELECTED.0
                            } else {
                                0
                            },
                            LVIS_SELECTED.0,
                        );
                    }
                }
                *selected = next;
            }
        }
        self.interaction.gesture.replace(Some(gesture));
        let _ = InvalidateRect(Some(h), None, false);
    }

    unsafe fn pan(&self) {
        let p = match self.interaction.gesture.borrow().as_ref() {
            Some(Gesture::BoxSelect { cursor, .. }) => *cursor,
            _ => return,
        };
        let before = self.scroll_offset();
        let delta = scale(16, self.metrics.get().dpi);
        self.scroll_to(
            before
                + if p.y < self.area().h / 2 {
                    -delta
                } else {
                    delta
                },
        );
        if self.scroll_offset() != before {
            self.drag(p);
        } else {
            let _ = KillTimer(Some(self.hwnd()), PAN);
        }
    }

    unsafe fn end_drag(&self, cancel: bool) {
        let h = self.hwnd();
        let _ = KillTimer(Some(h), PAN);
        let Some(gesture) = self.interaction.gesture.take() else {
            return;
        };
        if GetCapture() == h {
            let _ = ReleaseCapture();
        }
        match gesture {
            Gesture::Thumb(_) => {
                self.interaction.near.set(false);
                self.show_bar();
            }
            Gesture::BoxSelect {
                initial, origins, ..
            } if cancel => {
                self.clear();
                self.restoring.set(true);
                for index in initial {
                    let slot = self.data.borrow().projection.slot(index);
                    if let Some(slot) = slot {
                        self.set_state(slot, LVIS_SELECTED.0, LVIS_SELECTED.0);
                    }
                }
                self.restoring.set(false);
                self.selection.replace(origins);
                self.recheck();
            }
            _ => {}
        }
        let _ = InvalidateRect(Some(h), None, false);
    }

    pub(super) unsafe fn cancel_interaction(&self) {
        self.end_drag(false);
        self.interaction.press.set(None);
        self.interaction.blank_press.set(false);
        for id in [FRAME, IDLE] {
            let _ = KillTimer(Some(self.hwnd()), id);
        }
        self.interaction.hot.set(None);
        self.interaction.fade.set(None);
        self.interaction.near.set(false);
        self.interaction.scroll.set(None);
    }
}

fn marquee(anchor: Point, cursor: Point, scroll: i32) -> R {
    let y = anchor.y - scroll;
    R::new(
        anchor.x.min(cursor.x),
        y.min(cursor.y),
        (anchor.x - cursor.x).abs(),
        (y - cursor.y).abs(),
    )
}

unsafe extern "system" fn date_editor(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    top: usize,
) -> LRESULT {
    if m == WM_NCDESTROY {
        let _ = RemoveWindowSubclass(h, Some(date_editor), id);
    } else if m == WM_WINDOWPOSCHANGING && l.0 != 0 {
        let pos = &mut *(l.0 as *mut WINDOWPOS);
        if !pos.flags.contains(SWP_NOMOVE) {
            pos.y = top as i32;
        }
    }
    DefSubclassProc(h, m, w, l)
}

pub(super) unsafe extern "system" fn subclass(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    address: usize,
) -> LRESULT {
    let view = &*(address as *const FileView);
    let p = Point::new(l.0 as i16 as i32, (l.0 >> 16) as i16 as i32);
    match m {
        CHECKED => {
            view.checked();
            return LRESULT(0);
        }
        FILE_AT => {
            let index = view
                .hit_slot(Point::new(w.0 as i32, l.0 as i32))
                .and_then(|slot| view.data.borrow().projection.file(slot));
            return LRESULT(index.map_or(0, |i| i as isize + 1));
        }
        SLOT_OF => {
            let slot = view.data.borrow().projection.slot(w.0);
            return LRESULT(slot.map_or(0, |i| i as isize + 1));
        }
        COLUMN_SHIFT => return LRESULT(view.shift(w.0) as isize),
        ROW_SHIFT => {
            return LRESULT(view.dates.get().shift(w.0, view.metrics.get().columns) as isize)
        }
        WM_HSCROLL => return LRESULT(0),
        WM_NCDESTROY => {
            let _ = RemoveWindowSubclass(h, Some(subclass), 1);
            view.hwnd.set(HWND::default());
        }
        WM_LBUTTONDOWN if view.begin_drag(p, w.0) => return LRESULT(0),
        WM_LBUTTONUP if view.manipulating() => {
            view.end_drag(false);
            return LRESULT(0);
        }
        WM_MOUSEMOVE if view.manipulating() => {
            view.drag(p);
            return LRESULT(0);
        }
        WM_CANCELMODE | WM_CAPTURECHANGED => view.end_drag(m == WM_CANCELMODE),
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize && view.manipulating() => {
            view.end_drag(true);
            return LRESULT(0);
        }
        WM_KEYDOWN if (VK_PRIOR.0..=VK_DOWN.0).contains(&(w.0 as u16)) => {
            let prev = view.scroll_offset();
            let result = if !view.sections.borrow().is_empty() || view.metrics.get().compact {
                view.navigate(w, l)
            } else {
                DefSubclassProc(h, m, w, l)
            };
            if view.scroll_offset() != prev {
                view.push(Event::Scroll);
            }
            return result;
        }
        WM_TIMER if w.0 == FRAME || w.0 == IDLE => {
            view.tick(w.0);
            return LRESULT(0);
        }
        WM_TIMER if w.0 == PAN => {
            view.pan();
            return LRESULT(0);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_RBUTTONDBLCLK | WM_MOUSEMOVE => {
            let native = match m {
                WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                    view.interaction.press.set(Some((p, m == WM_RBUTTONDOWN)));
                    view.press_point(p)
                }
                WM_MOUSEMOVE if w.0 & 3 != 0 => p,
                WM_LBUTTONUP | WM_RBUTTONUP => view.press_point(p),
                _ => view.control_point(p),
            };
            let pos = (native.x as u16 as isize) | ((native.y as u16 as isize) << 16);
            return DefSubclassProc(h, m, w, LPARAM(pos));
        }
        _ => {}
    }
    DefSubclassProc(h, m, w, l)
}
impl FileView {
    pub(super) unsafe fn overlays(&self, dc: HDC) {
        let dpi = self.metrics.get().dpi;
        let d = |n| scale(n, dpi);
        if !self.sections.borrow().is_empty() {
            let saved = SaveDC(dc);
            let area = self.area();
            SetBkMode(dc, TRANSPARENT);
            SelectObject(dc, self.font.get().into());
            SetTextColor(dc, COLORREF(0xffffff));
            for (index, title, collapsed) in self.sections.borrow().iter() {
                let Some(slot) = self.data.borrow().projection.slot(*index) else {
                    continue;
                };
                let Some(mut r) = self.tile_bounds(slot) else {
                    continue;
                };
                r.h = self.dates.get().header_height(self.metrics.get().height);
                if r.bottom() < 0 || r.y >= area.h {
                    continue;
                }
                let size = d(14);
                let mut arrow = self.interaction.arrows[usize::from(*collapsed)].borrow_mut();
                if arrow.as_ref().is_none_or(|image| image.w != size) {
                    let mask = if *collapsed {
                        crate::ui::icons::CHEVRON_RIGHT
                    } else {
                        crate::ui::icons::CHEVRON_DOWN
                    };
                    *arrow = date_arrow(mask, size).ok();
                }
                if let Some(icon) = arrow.as_ref() {
                    icon.icon(dc, d(6), r.center().y - size / 2, size);
                }
                r.x = d(23);
                r.w = area.w - r.x - d(7);
                let mut text = title.encode_utf16().collect::<Vec<_>>();
                let mut rect = RECT {
                    left: r.x,
                    top: r.y,
                    right: r.right(),
                    bottom: r.bottom(),
                };
                DrawTextW(
                    dc,
                    &mut text,
                    &mut rect,
                    DT_NOPREFIX | DT_SINGLELINE | DT_END_ELLIPSIS | DT_VCENTER,
                );
                let mut extent = SIZE::default();
                let _ = GetTextExtentPoint32W(dc, &text, &mut extent);
                let x = r.x + extent.cx + d(9);
                fill(
                    dc,
                    R::new(x, r.center().y, r.right() - x, d(1)),
                    0xffffff,
                    50,
                );
            }
            let _ = RestoreDC(dc, saved);
        }
        if let Some(Gesture::BoxSelect { anchor, cursor, .. }) =
            self.interaction.gesture.borrow().as_ref()
        {
            let area = self.area();
            let rect = marquee(*anchor, *cursor, self.scroll_offset());
            let r = R::new(
                rect.x,
                rect.y.max(-1),
                rect.w,
                rect.bottom().min(area.h + 1) - rect.y.max(-1),
            );
            if r.w > 0 && r.h > 0 {
                fill(dc, r, 0x68bbff, 55);
                let brush = CreateSolidBrush(COLORREF(0xffd496));
                FrameRect(
                    dc,
                    &RECT {
                        left: r.x,
                        top: r.y,
                        right: r.right(),
                        bottom: r.bottom(),
                    },
                    brush,
                );
                let _ = DeleteObject(brush.into());
            }
        }
        if let Some((start, last)) = self.interaction.scroll.get() {
            if let Some(scroll) = self.scroll() {
                let max = if self.interaction.near.get() {
                    208.
                } else {
                    150.
                };
                let fade = if self.animations.get() && IsWindowVisible(self.hwnd()).as_bool() {
                    let elapsed = if self.interaction.near.get() {
                        0.
                    } else {
                        last.elapsed().as_secs_f32()
                    };
                    (start.elapsed().as_secs_f32().min(0.95 - elapsed) / 0.15).clamp(0., 1.)
                } else {
                    1.
                };
                thumb(dc, scroll.thumb, (max * fade) as u8);
            }
        }
    }
}

unsafe fn date_arrow(mask: crate::image::Mask, size: i32) -> Result<Image> {
    let mut image = Image::new(size, size)?;
    let pixels = image.pixels();
    pixels.fill(0);
    crate::image::stamp(
        pixels,
        size,
        mask,
        Point::new(size / 2, size / 2),
        size,
        0xffffff,
    );
    for pixel in pixels {
        *pixel = (*pixel & 0xff) * 0x01010101;
    }
    Ok(image)
}

unsafe fn fill(dc: HDC, r: R, rgb: u32, alpha: u8) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    if let Ok(mut solid) = Image::new(1, 1) {
        solid.pixels()[0] = rgb;
        let _ = AlphaBlend(
            dc,
            r.x,
            r.y,
            r.w,
            r.h,
            solid.dc,
            0,
            0,
            1,
            1,
            BLENDFUNCTION {
                SourceConstantAlpha: alpha,
                ..Default::default()
            },
        );
    }
}

unsafe fn thumb(dc: HDC, r: R, alpha: u8) {
    let Ok(mut layer) = Image::new(r.w, r.h) else {
        return;
    };
    let radius = r.w as f32 / 2.;
    for (index, pixel) in layer.pixels().iter_mut().enumerate() {
        let x = (index as i32 % r.w) as f32 + 0.5 - radius;
        let y = index as i32 / r.w;
        let dy = (radius - 0.5 - y.min(r.h - 1 - y) as f32).max(0.);
        let edge = (radius + 0.5 - x.hypot(dy)).clamp(0., 1.);
        *pixel = 0x01010101 * ((255. * edge) as u32);
    }
    let _ = AlphaBlend(
        dc,
        r.x,
        r.y,
        r.w,
        r.h,
        layer.dc,
        0,
        0,
        r.w,
        r.h,
        BLENDFUNCTION {
            SourceConstantAlpha: alpha,
            AlphaFormat: 1,
            ..Default::default()
        },
    );
}
