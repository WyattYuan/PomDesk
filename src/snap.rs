use crate::{
    geometry::{dip, file_cell, min_height, scale, Edge, Grid, Screen, R},
    host::Panel,
    image::{Image, Label},
    model::{Group, Placement},
    preferences::Style,
};
use windows::{
    core::Result,
    Win32::{
        Foundation::{COLORREF, HWND},
        UI::WindowsAndMessaging::{SetLayeredWindowAttributes, LWA_ALPHA, LWA_COLORKEY},
    },
};

#[derive(Default)]
pub struct Assist {
    vertical: Option<i32>,
    horizontal: Option<i32>,
    caption: Option<String>,
    overlays: [Option<Panel>; 3],
    merge_preview: Option<Panel>,
}

#[derive(Clone, Copy)]
enum Drag {
    Move,
    Start,
    End,
    Fixed,
}

impl Drag {
    fn axis(edge: Option<Edge>, sides: impl FnOnce(Edge) -> (bool, bool)) -> Self {
        match edge.map(sides) {
            None => Self::Move,
            Some((true, _)) => Self::Start,
            Some((_, true)) => Self::End,
            _ => Self::Fixed,
        }
    }

    fn snap(
        self,
        start: &mut i32,
        size: &mut i32,
        limit: i32,
        minimum: i32,
        targets: impl Iterator<Item = i32>,
    ) -> Option<i32> {
        let end = *start + *size;
        let mut best = None;
        let mut distance = 9;
        for target in [0, limit].into_iter().chain(targets) {
            for (side, allowed) in [
                (*start, matches!(self, Self::Move | Self::Start)),
                (end, matches!(self, Self::Move | Self::End)),
            ] {
                let delta = target - side;
                if !allowed || delta.abs() >= distance {
                    continue;
                }
                let (pos, length) = match self {
                    Self::Move => (*start + delta, *size),
                    Self::Start => (target, end - target),
                    Self::End => (*start, target - *start),
                    Self::Fixed => continue,
                };
                if pos >= 0 && pos + length <= limit && length >= minimum {
                    best = Some((pos, length, target));
                    distance = delta.abs();
                }
            }
        }
        let (pos, length, target) = best?;
        *start = pos;
        *size = length;
        Some(target)
    }

    fn grid(
        self,
        start: &mut i32,
        size: &mut i32,
        limit: i32,
        minimum: i32,
        step: i32,
        space: impl Fn(i32) -> i32,
    ) {
        let end = *start + *size;
        let available = match self {
            Self::Start => end,
            Self::End => limit - *start,
            _ => return,
        };
        if available < minimum {
            return;
        }
        let n = (space(*size) + step / 2) / step;
        let cells = n
            .max((space(minimum) + step - 1) / step)
            .min(space(available) / step);
        if cells < 1 {
            return;
        }
        let (mut lo, mut hi) = (minimum, available);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if space(mid) >= cells * step {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        *size = lo;
        if matches!(self, Self::Start) {
            *start = end - *size;
        }
    }
}

impl Assist {
    #[allow(clippy::too_many_arguments)]
    pub fn adjust(
        &mut self,
        screen: &Screen,
        mut proposed: Placement,
        group: &Group,
        others: &[Group],
        edge: Option<Edge>,
        style: Style,
        enabled: bool,
        ctrl: bool,
        shift: bool,
    ) -> Placement {
        self.vertical = None;
        self.horizontal = None;
        self.caption = None;
        let dpi = screen.dpi;
        let area = screen.area;
        let (_, column, row) = file_cell(style, group.current().compact);
        let column = scale(column, dpi).max(1);
        let row = scale(row, dpi).max(1);
        let x = Drag::axis(edge, |e| (e.left, e.right));
        let y = Drag::axis(edge, |e| (e.top, e.bottom));
        let w = dip(area.w, dpi);
        let h = dip(area.h, dpi);
        let min_h = if edge.is_some() {
            min_height(group, style, dpi)
        } else {
            1
        };
        let p = &mut proposed;
        if ctrl && edge.is_some() && !shift {
            let files = |w, h| {
                Grid::file_area(
                    R::new(0, 0, scale(w, dpi), scale(h, dpi)),
                    dpi,
                    group,
                    style,
                )
            };
            x.grid(&mut p.x, &mut p.w, w, 160, column, |width| {
                files(width, p.h).w
            });
            y.grid(&mut p.y, &mut p.h, h, min_h, row, |height| {
                files(p.w, height).h
            });
        } else if enabled && !shift {
            let peers = others
                .iter()
                .filter(|g| g.id != group.id && g.rect.display == screen.name)
                .map(|g| screen.frame(&g.rect, g.folded));
            self.vertical = x.snap(
                &mut p.x,
                &mut p.w,
                w,
                160,
                peers
                    .clone()
                    .flat_map(|r| [r.x, r.right()])
                    .map(|v| dip(v - area.x, dpi)),
            );
            let mut height = if group.folded { 30 } else { p.h };
            self.horizontal = y.snap(
                &mut p.y,
                &mut height,
                h,
                min_h,
                peers
                    .flat_map(|r| [r.y, r.bottom()])
                    .map(|v| dip(v - area.y, dpi)),
            );
            if !group.folded {
                p.h = height;
            }
        }
        if edge.is_some() {
            let frame = screen.frame(p, false);
            let files = Grid::file_area(frame, dpi, group, style);
            let cols = (files.w / column).max(1);
            let count = files.h / row;
            self.caption = Some(format!("{cols} 列 × {count} 行"));
        }
        proposed
    }

    pub unsafe fn show(&mut self, root: HWND, screen: &Screen, frame: R) {
        self.merge_preview = None;
        let dpi = screen.dpi;
        let d = |n| scale(n, dpi);
        let a = screen.area;
        let thickness = d(1).max(1);
        let vertical = self
            .vertical
            .map(|x| R::new((a.x + d(x)).min(a.right() - thickness), a.y, thickness, a.h));
        let horizontal = self.horizontal.map(|y| {
            R::new(
                a.x,
                (a.y + d(y)).min(a.bottom() - thickness),
                a.w,
                thickness,
            )
        });
        let label = self.caption.as_ref().map(|_| {
            let w = d(120).min(a.w);
            let h = d(30).min(a.h);
            R::new(
                (frame.center().x - w / 2).clamp(a.x, a.right() - w),
                (frame.center().y - h / 2).clamp(a.y, a.bottom() - h),
                w,
                h,
            )
        });
        for (slot, (rect, caption)) in self.overlays.iter_mut().zip([
            (vertical, None),
            (horizontal, None),
            (label, self.caption.as_deref()),
        ]) {
            if let Some(rect) = rect {
                if present(slot, root, rect, dpi, caption).is_ok() {
                    continue;
                }
            }
            *slot = None;
        }
    }

    pub unsafe fn merge(&mut self, root: HWND, screen: &Screen, rect: R) {
        self.overlays = Default::default();
        if self
            .merge_preview
            .as_ref()
            .is_none_or(|panel| !panel.live())
        {
            self.merge_preview = Panel::hint(root).ok();
        }
        let Some(panel) = self.merge_preview.as_mut() else {
            return;
        };
        if panel.rect.w != rect.w || panel.rect.h != rect.h || panel.dpi != screen.dpi {
            let Ok(mut image) = Image::new(rect.w, rect.h) else {
                self.merge_preview = None;
                return;
            };
            let bounds = R::new(0, 0, rect.w, rect.h);
            let d = |n| scale(n, screen.dpi);
            image.pixels().fill(0);
            image.fill(bounds, d(12), 0x8fead7, 256);
            image.fill(bounds.inset(d(2)), d(10), 0, 256);
            if SetLayeredWindowAttributes(panel.hwnd, COLORREF(0), 235, LWA_ALPHA | LWA_COLORKEY)
                .is_err()
            {
                self.merge_preview = None;
                return;
            }
            *panel.surface() = Some(image);
        }
        if panel.present(root, 0, rect, screen.dpi).is_err() {
            self.merge_preview = None;
        }
    }

    #[cfg(test)]
    pub fn visible(&self) -> bool {
        self.overlays.iter().any(Option::is_some) || self.merge_preview.is_some()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

unsafe fn present(
    slot: &mut Option<Panel>,
    root: HWND,
    rect: R,
    dpi: i32,
    caption: Option<&str>,
) -> Result<()> {
    if slot.as_ref().is_none_or(|p| !p.live()) {
        *slot = Some(Panel::hint(root)?);
    }
    let panel = slot.as_mut().unwrap();
    if caption.is_some() || panel.rect.w != rect.w || panel.rect.h != rect.h {
        let mut image = Image::new(rect.w, rect.h)?;
        let bounds = R::new(0, 0, rect.w, rect.h);
        if let Some(caption) = caption {
            image.fill(bounds, 0, 0x262a30, 256);
            Label::new("Microsoft YaHei UI", scale(13, dpi), 0xffffff, false)
                .draw(&mut image, caption, bounds);
        } else {
            image.fill(bounds, 0, 0x67e8ff, 256);
        }
        *panel.surface() = Some(image);
    }
    panel.present(root, 0, rect, dpi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Content, Tab};

    fn screen(dpi: i32) -> Screen {
        let area = R::new(-1600, 30, scale(1000, dpi), scale(800, dpi));
        Screen {
            name: "left".into(),
            area,
            full: area,
            dpi,
        }
    }
    fn group(id: u64, x: i32, y: i32) -> Group {
        Group {
            id,
            rect: Placement {
                display: "left".into(),
                x,
                y,
                w: 300,
                h: 200,
            },
            folded: false,
            tabs: vec![Tab::new("test".into(), Content::Links(vec![]))],
            active: 0,
        }
    }

    #[test]
    fn move_aligns_visible_edges_on_this_screen() {
        let mut assist = Assist::default();
        let mut g = group(1, 403, 125);
        let mut peer = group(2, 100, 100);
        peer.folded = true;
        let mut other = group(3, 402, 124);
        other.rect.display = "right".into();
        let peers = [peer, other, g.clone()];
        let mut drag = |g: &Group, shift| {
            assist.adjust(
                &screen(144),
                g.rect.clone(),
                g,
                &peers,
                None,
                Style::default(),
                true,
                false,
                shift,
            )
        };
        assert_eq!(drag(&g, true), g.rect);
        assert_eq!(drag(&g, false), group(1, 400, 130).rect);
        g.folded = true;
        g.rect.x = 696;
        g.rect.y = 764;
        assert_eq!(drag(&g, false), group(1, 700, 770).rect);
    }

    #[test]
    fn resize_snaps_only_active_edge_and_preserves_minimum() {
        let mut assist = Assist::default();
        let edge = Some(Edge {
            left: true,
            top: false,
            right: false,
            bottom: false,
        });
        let mut g = group(1, 403, 104);
        let peers = [group(2, 100, 100)];
        let mut resize = |g: &Group| {
            assist.adjust(
                &screen(96),
                g.rect.clone(),
                g,
                &peers,
                edge,
                Style::default(),
                true,
                false,
                false,
            )
        };
        let p = resize(&g);
        assert_eq!((p.x, p.w, p.y, p.h), (400, 303, 104, 200));
        g.rect.x = 396;
        g.rect.w = 160;
        assert_eq!(resize(&g), g.rect);
    }

    #[test]
    fn ctrl_keeps_opposite_corner_and_fits_complete_cells() {
        let mut assist = Assist::default();
        let edge = Some(Edge {
            left: true,
            top: true,
            right: false,
            bottom: false,
        });
        let g = group(1, 403, 200);
        let small = Style {
            icon_size: 48,
            label_size: 12,
            ..Style::default()
        };
        for (style, column, row) in [(small, 76, 99), (Style::default(), 83, 109)] {
            for dpi in [96, 120, 144, 192] {
                let s = screen(dpi);
                let mut resize = |shift| {
                    assist.adjust(&s, g.rect.clone(), &g, &[], edge, style, false, true, shift)
                };
                assert_eq!(resize(true), g.rect);
                let p = resize(false);
                assert_eq!((p.x + p.w, p.y + p.h), (703, 400));
                let files = Grid::new(s.frame(&p, false), dpi, &g, 0, style).area;
                assert!((0..=1).contains(&(files.w - 4 * scale(column, dpi))));
                assert!((0..=1).contains(&(files.h - 2 * scale(row, dpi))));
                assert_eq!(assist.caption.as_deref(), Some("4 列 × 2 行"));
            }
        }
    }

    #[test]
    fn compact_grid_accounts_for_sidebar_and_hidden_title() {
        let mut assist = Assist::default();
        let edge = Some(Edge {
            left: false,
            top: false,
            right: true,
            bottom: true,
        });
        let mut g = group(1, 20, 20);
        g.rect.w = 450;
        g.rect.h = 180;
        g.tabs[0].compact = true;
        g.tabs.push(g.tabs[0].clone());
        let style = Style {
            show_title: false,
            tab_position: crate::preferences::Edge::Right,
            ..Style::default()
        };
        for dpi in [96, 120, 144, 192] {
            let s = screen(dpi);
            let p = assist.adjust(&s, g.rect.clone(), &g, &[], edge, style, true, true, false);
            let files = Grid::new(s.frame(&p, false), dpi, &g, 0, style).area;
            assert!((0..=1).contains(&(files.w - 2 * scale(174, dpi))));
            assert!((0..=1).contains(&(files.h - 6 * scale(28, dpi))));
            assert_eq!(assist.caption.as_deref(), Some("2 列 × 6 行"));
        }
    }
}
