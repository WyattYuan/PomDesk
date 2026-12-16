mod editor;

use crate::{
    geometry::{scale, Grid, Point, R},
    glass,
    image::{Image, Label},
    model::{Note, MAX_LINKS},
    preferences::{Fonts, Style},
    ui::icons::{PENCIL_LINE, SQUARE_X},
};
use std::collections::HashMap;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::ClientToScreen,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

#[derive(Default)]
pub struct Notes {
    sheets: HashMap<u64, Sheet>,
    dark: bool,
}

#[derive(Default)]
struct Sheet {
    area: R,
    dpi: i32,
    height: i32,
    first: usize,
    wheel: i32,
    selected: Option<usize>,
    press: Option<Press>,
}

#[derive(Clone, Copy)]
enum Press {
    Check(usize),
    Move {
        index: usize,
        start: Point,
        insert: Option<usize>,
    },
}

impl Sheet {
    fn px(&self, dip: i32) -> i32 {
        scale(dip, self.dpi)
    }

    fn page(&self) -> usize {
        (self.area.h / self.height).max(1) as usize
    }

    fn limit(&self, count: usize) -> usize {
        let page = self.page();
        // Keep an empty row for adding items without hiding the last item.
        (count + usize::from(page > 1)).saturating_sub(page)
    }

    fn reveal(&mut self, index: usize) {
        self.first = self
            .first
            .clamp((index + 1).saturating_sub(self.page()), index);
        self.selected = Some(index);
    }

    fn row(&self, point: Point, count: usize) -> Option<usize> {
        if !self.area.has(point) {
            return None;
        }
        let offset = ((point.y - self.area.y) / self.height) as usize;
        let index = self.first + offset;
        (offset < self.page() && index < count).then_some(index)
    }

    fn top(&self, index: usize) -> i32 {
        self.area.y + (index as i32 - self.first as i32) * self.height
    }

    fn step_drag(&mut self, p: Point, count: usize) {
        let Some(Press::Move {
            index,
            start,
            insert,
        }) = self.press
        else {
            return;
        };
        if insert.is_none() && (p.y - start.y).abs().max((p.x - start.x).abs()) < self.px(4) {
            return;
        }
        if p.y < self.area.y {
            self.first = self.first.saturating_sub(1);
        } else if p.y >= self.area.bottom() {
            self.first = (self.first + 1).min(self.limit(count));
        }
        let offset =
            ((p.y - self.area.y + self.height / 2) / self.height).clamp(0, self.page() as i32);
        self.press = Some(Press::Move {
            index,
            start,
            insert: Some((self.first + offset as usize).min(count)),
        });
    }

    unsafe fn edit(&mut self, hwnd: HWND, notes: &mut Vec<Note>, index: Option<usize>) {
        let start = index.unwrap_or(notes.len());
        let end = start + usize::from(index.is_some());
        let capacity = MAX_LINKS - notes.len() + usize::from(index.is_some());
        if let Some(items) = editor::edit(hwnd, notes.get(start), capacity) {
            notes.splice(start..end, items);
            self.reveal(start);
        }
    }

    unsafe fn menu(&self, hwnd: HWND, p: Point, dark: bool) -> Result<Option<u32>> {
        let mut pt = POINT { x: p.x, y: p.y };
        ClientToScreen(hwnd, &mut pt).ok()?;
        let menu = CreatePopupMenu()?;
        let result = (|| {
            AppendMenuW(menu, MF_STRING, 1, w!("编辑事项"))?;
            AppendMenuW(menu, MF_STRING, 2, w!("删除事项"))?;
            let point = Point::new(pt.x, pt.y);
            let command = glass::track(hwnd, menu, point, self.dpi as u32, dark, |id, _| {
                Some(if id == 1 { PENCIL_LINE } else { SQUARE_X })
            })
            .unwrap_or_else(|_| {
                let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
                let id = TrackPopupMenu(menu, flags, pt.x, pt.y, None, hwnd, None).0;
                (id > 0).then_some(id as u32)
            });
            Ok(command)
        })();
        let _ = DestroyMenu(menu);
        result
    }

    unsafe fn key(&mut self, hwnd: HWND, notes: &mut Vec<Note>, key: VIRTUAL_KEY) -> bool {
        let index = self.selected.filter(|&i| i < notes.len());
        match key {
            VK_V if GetKeyState(VK_CONTROL.0 as _) < 0 => self.paste(hwnd, notes),
            VK_ESCAPE if self.press.is_some() => {
                self.press = None;
                let _ = ReleaseCapture();
            }
            VK_RETURN | VK_F2 => self.edit(hwnd, notes, index),
            VK_INSERT => self.edit(hwnd, notes, None),
            VK_SPACE => {
                let Some(index) = index else { return false };
                let note = &mut notes[index];
                note.done = !note.done;
            }
            VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT if !notes.is_empty() => {
                let i = index.unwrap_or(self.first);
                let next = match key {
                    VK_HOME => 0,
                    VK_END => notes.len() - 1,
                    VK_PRIOR => i.saturating_sub(self.page()),
                    VK_NEXT => i + self.page(),
                    VK_UP => i.saturating_sub(1),
                    _ => i + usize::from(index.is_some()),
                };
                self.reveal(next.min(notes.len() - 1));
            }
            _ => return false,
        }
        true
    }

    unsafe fn paste(&mut self, hwnd: HWND, notes: &mut Vec<Note>) {
        if let Some(items) = editor::paste(hwnd, MAX_LINKS - notes.len()) {
            let first = notes.len();
            notes.extend(items);
            self.reveal(first);
        }
    }
}

impl Notes {
    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
    }

    pub unsafe fn input(
        &mut self,
        id: u64,
        hwnd: HWND,
        notes: &mut Vec<Note>,
        msg: &MSG,
        point: Point,
    ) -> bool {
        let Some(sheet) = self.sheets.get_mut(&id) else {
            return false;
        };
        if GetCapture() != hwnd {
            sheet.press = None;
        }
        let row = sheet.row(point, notes.len());
        let check = point.x < sheet.area.x + sheet.px(28);
        match msg.message {
            WM_LBUTTONDOWN => {
                let _ = SetFocus(Some(hwnd));
                sheet.selected = row;
                if let Some(index) = row {
                    SetCapture(hwnd);
                    sheet.press = Some(if check {
                        Press::Check(index)
                    } else {
                        Press::Move {
                            index,
                            start: point,
                            insert: None,
                        }
                    });
                }
            }
            WM_MOUSEMOVE if sheet.press.is_some() => sheet.step_drag(point, notes.len()),
            WM_LBUTTONUP => {
                if let Some(press) = sheet.press.take() {
                    let _ = ReleaseCapture();
                    match press {
                        Press::Check(i) if row == Some(i) && check => {
                            notes[i].done = !notes[i].done
                        }
                        Press::Move {
                            index,
                            insert: Some(slot),
                            ..
                        } if index < notes.len()
                            && slot <= notes.len()
                            && point.x >= sheet.area.x
                            && point.x < sheet.area.right() =>
                        {
                            let to = slot - usize::from(index < slot);
                            let note = notes.remove(index);
                            notes.insert(to, note);
                            sheet.reveal(to);
                        }
                        _ => {}
                    }
                }
            }
            WM_LBUTTONDBLCLK => {
                if !check || row.is_none() {
                    sheet.edit(hwnd, notes, row);
                }
            }
            WM_RBUTTONDOWN if row.is_some() => sheet.selected = row,
            WM_RBUTTONUP => {
                let Some(index) = row else { return false };
                match sheet.menu(hwnd, point, self.dark) {
                    Ok(Some(1)) => sheet.edit(hwnd, notes, row),
                    Ok(Some(2)) => {
                        notes.remove(index);
                        sheet.selected = None;
                    }
                    _ => {}
                }
            }
            WM_MOUSEWHEEL => {
                sheet.wheel += (msg.wParam.0 >> 16) as i16 as i32;
                let lines = (sheet.wheel / 120) * sheet.page().min(3) as i32;
                sheet.wheel %= 120;
                sheet.first = sheet
                    .first
                    .saturating_add_signed(-lines as isize)
                    .min(sheet.limit(notes.len()));
            }
            WM_PASTE => sheet.paste(hwnd, notes),
            WM_KEYDOWN => return sheet.key(hwnd, notes, VIRTUAL_KEY(msg.wParam.0 as _)),
            _ => return false,
        }
        true
    }

    pub unsafe fn paint(
        &mut self,
        id: u64,
        out: &mut Image,
        grid: &Grid,
        notes: &[Note],
        style: Style,
        fonts: &Fonts,
    ) {
        let sheet = self.sheets.entry(id).or_default();
        let area = grid.area;
        let d = |n| grid.d(n);
        let size = d(style.label_size);
        let narrow = area.w < d(264)
            && area.h >= size + d(20)
            && notes.iter().any(|n| n.remind_at.is_some());
        let height = size.max(d(14)) + d(if narrow { 29 } else { 15 });
        sheet.area = area;
        sheet.height = height.min(area.h).max(1);
        sheet.dpi = grid.dpi;
        sheet.first = sheet.first.min(sheet.limit(notes.len()));
        sheet.selected = sheet.selected.filter(|&i| i < notes.len());
        if sheet.press.is_some() && GetCapture().is_invalid() {
            sheet.press = None;
        }
        if grid.folded || area.h < d(15) || area.w < d(34) {
            return;
        }
        let ink = style.label_color;
        let label = Label::new(&fonts.label, size, ink, style.label_shadow);
        if notes.is_empty() {
            label.draw(out, "双击添加事项", area);
            return;
        }
        let date = Label::new(&fonts.label, d(11), ink, style.label_shadow);
        for (index, note) in notes
            .iter()
            .enumerate()
            .skip(sheet.first)
            .take(sheet.page())
        {
            let row = R::new(area.x, sheet.top(index), area.w, sheet.height);
            if sheet.selected == Some(index) {
                out.fill(row.inset(d(1)), d(6), ink, 30);
            }
            let center = row.center();
            let box_x = row.x + d(7);
            let box_y = center.y - d(7);
            let stroke = |out: &mut Image, x1: i32, y1: i32, x2: i32, y2: i32, color: u32| {
                out.stroke(
                    ((box_x + d(x1)) as f32, (box_y + d(y1)) as f32),
                    ((box_x + d(x2)) as f32, (box_y + d(y2)) as f32),
                    grid.dpi as f32 / 72.,
                    color,
                    242,
                );
            };
            if note.done {
                out.fill(R::new(box_x, box_y, d(14), d(14)), d(3), ink, 236);
                let mark = if ink & 0xff00 > 0x7f00 {
                    0x232323
                } else {
                    0xffffff
                };
                stroke(out, 3, 7, 6, 10, mark);
                stroke(out, 6, 10, 11, 4, mark);
            } else {
                stroke(out, 1, 1, 13, 1, ink);
                stroke(out, 13, 1, 13, 13, ink);
                stroke(out, 13, 13, 1, 13, ink);
                stroke(out, 1, 13, 1, 1, ink);
            }
            let left = area.x + d(29);
            let mut text = R::new(left, row.y, area.right() - d(9) - left, row.h);
            if let Some(t) = note
                .remind_at
                .filter(|_| !note.done)
                .and_then(editor::local_time)
            {
                let time = format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}",
                    t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute
                );
                let width = date.measure(out.dc, &time).min(text.w);
                let bounds = if narrow {
                    text.h -= d(15);
                    R::new(left, text.bottom() - d(2), width, d(15))
                } else {
                    let right = text.right();
                    text.w -= width + d(6);
                    R::new(right - width, row.y, width, row.h)
                };
                date.draw(out, &time, bounds);
            }
            text.w = text.w.min(label.measure(out.dc, &note.text));
            label.draw(out, &note.text, text);
            if note.done && text.w > 0 {
                out.fill(R::new(text.x, text.center().y, text.w, d(1)), 0, ink, 200);
            }
        }
        if let Some(Press::Move {
            insert: Some(i), ..
        }) = sheet.press
        {
            let y = sheet.top(i).clamp(area.y, area.bottom() - d(2));
            out.fill(
                R::new(area.x + d(4), y, area.w - d(8), d(2)),
                d(1),
                0x87ceff,
                256,
            );
        }
        let limit = sheet.limit(notes.len());
        if limit > 0 {
            let thumb = (area.h * sheet.page() as i32 / (notes.len() + 1) as i32).max(d(12));
            let y = area.y + (area.h - thumb) * sheet.first as i32 / limit as i32;
            out.fill(R::new(area.right() - d(4), y, d(3), thumb), d(2), ink, 132);
        }
    }
}
