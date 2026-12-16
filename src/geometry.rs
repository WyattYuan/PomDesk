use crate::{
    model::{Group, Placement},
    preferences::{Align, Edge as TabEdge, Style},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}
impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct R {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl R {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(self) -> i32 {
        self.y + self.h
    }
    pub fn inset(self, n: i32) -> Self {
        Self::new(self.x + n, self.y + n, self.w - 2 * n, self.h - 2 * n)
    }
    pub fn has(self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.right() && p.y < self.bottom()
    }
    pub fn local(self, p: Point) -> Point {
        Point::new(p.x - self.x, p.y - self.y)
    }
    pub fn center(self) -> Point {
        Point::new(self.x + self.w / 2, self.y + self.h / 2)
    }
    pub fn to_screen(self, p: Point) -> Point {
        Point::new(p.x + self.x, p.y + self.y)
    }
    fn bounded(self, b: R) -> R {
        let w = self.w.clamp(1, b.w);
        let h = self.h.clamp(1, b.h);
        R::new(
            self.x.clamp(b.x, b.right() - w),
            self.y.clamp(b.y, b.bottom() - h),
            w,
            h,
        )
    }
}

pub fn scale(n: i32, dpi: i32) -> i32 {
    (n as f64 * dpi as f64 / 96.).round() as i32
}
pub fn dip(n: i32, dpi: i32) -> i32 {
    (n as f64 * 96. / dpi as f64).round() as i32
}

/// Returns icon size, minimum column width and row height in DIPs.
pub fn file_cell(style: Style, compact: bool) -> (i32, i32, i32) {
    let size = style.label_size;
    if compact {
        (20.max(size), 174.max(12 * size), 28.max(size * 8 / 5 + 6))
    } else {
        let side = style.icon_size;
        let extra = if style.labels {
            20 + (size * 31 + 11) / 12
        } else {
            16
        };
        (side, side + 28, side + extra)
    }
}

pub fn min_height(group: &Group, style: Style, dpi: i32) -> i32 {
    let frame = R::new(
        0,
        0,
        scale(group.rect.w.max(160), dpi),
        scale(group.rect.h.max(96), dpi),
    );
    let files = Grid::file_area(frame, dpi, group, style);
    let row = file_cell(style, group.current().compact).2;
    let pixels = frame.h - files.h + scale(row, dpi);
    let logical = dip(pixels, dpi);
    (logical + i32::from(scale(logical, dpi) < pixels)).max(96)
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub name: String,
    pub area: R,
    pub full: R,
    pub dpi: i32,
}
impl Screen {
    pub fn place(&self, r: R) -> Placement {
        let u = |n| dip(n, self.dpi);
        Placement {
            display: self.name.clone(),
            x: u(r.x - self.area.x),
            y: u(r.y - self.area.y),
            w: u(r.w).clamp(160, 32768),
            h: u(r.h).clamp(96, 32768),
        }
    }
    pub fn frame(&self, p: &Placement, folded: bool) -> R {
        let d = |n: i32| scale(n.clamp(-1000000, 1000000), self.dpi);
        R::new(
            self.area.x + d(p.x),
            self.area.y + d(p.y),
            d(p.w.max(160)),
            d(if folded { 30 } else { p.h.max(96) }),
        )
        .bounded(self.area)
    }
    // Reserve space for the next title even when splitting at a work-area edge.
    pub fn cascade(&self, source: &Placement, count: usize) -> Vec<Placement> {
        let area = self.place(self.area);
        let frame = self.place(self.frame(source, false));
        let mut next = frame.clone();
        next.w = next.w.min((area.w - 64).max(160));
        next.h = next.h.min((area.h - 96).max(96));
        let max_x = area.w - next.w;
        let max_y = area.h - next.h;
        let start_x = frame.x.min(max_x);
        let start_y = frame.y.min(max_y);
        let dx = if start_x > max_x / 2 { -1 } else { 1 };
        let dy = if start_y > max_y / 2 { -1 } else { 1 };
        let rows = (start_y.max(max_y - start_y) / 32).max(1);
        let columns = (count as i32).div_euclid(rows) + 1;
        let step = (start_x.max(max_x - start_x) / columns).clamp(1, 48);
        (0..count as i32)
            .map(|i| {
                let row = i % rows + 1;
                next.y = (start_y + dy * row * 32).clamp(0, max_y);
                next.x = (start_x + dx * ((i / rows + 1) * step)).clamp(0, max_x);
                next.clone()
            })
            .collect()
    }
    pub fn dragged(&self, p: &Placement, offset: Point, mouse: Point, folded: bool) -> Placement {
        let mut out = p.clone();
        out.display = self.name.clone();
        out.x = dip(mouse.x - self.area.x, self.dpi) - offset.x;
        out.y = dip(mouse.y - self.area.y, self.dpi) - offset.y;
        let r = self.frame(&out, folded);
        out.x = dip(r.x - self.area.x, self.dpi);
        out.y = dip(r.y - self.area.y, self.dpi);
        out
    }
    pub fn resize(
        &self,
        original: R,
        edge: Edge,
        delta: Point,
        group: &Group,
        style: Style,
    ) -> Placement {
        let (mut l, mut t, mut r, mut b) =
            (original.x, original.y, original.right(), original.bottom());
        let minw = scale(160, self.dpi).min(self.area.w);
        let minh = scale(min_height(group, style, self.dpi), self.dpi).min(self.area.h);
        if edge.left {
            l = (l + delta.x).max(self.area.x).min(r - minw)
        }
        if edge.top {
            t = (t + delta.y).max(self.area.y).min(b - minh)
        }
        if edge.right {
            r = (r + delta.x).min(self.area.right()).max(l + minw)
        }
        if edge.bottom {
            b = (b + delta.y).min(self.area.bottom()).max(t + minh)
        }
        self.place(R::new(l, t, r - l, b - t).bounded(self.area))
    }
}
pub fn nearest(screens: &[Screen], p: Point) -> usize {
    screens
        .iter()
        .enumerate()
        .min_by_key(|(_, s)| {
            let r = s.full;
            let x = i64::from(p.x - p.x.clamp(r.x, r.right() - 1));
            let y = i64::from(p.y - p.y.clamp(r.y, r.bottom() - 1));
            x * x + y * y
        })
        .map_or(0, |(i, _)| i)
}
pub fn project(screens: &[Screen], p: &Placement, folded: bool) -> (usize, R) {
    let i = screens
        .iter()
        .position(|s| s.name == p.display)
        .unwrap_or(0);
    (i, screens[i].frame(p, folded))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hit {
    #[default]
    Blank,
    Edge(Edge),
    Title,
    Folder,
    Back,
    Menu,
    Lock,
    View,
    Fold,
    Tab(usize),
    Prev,
    Next,
    Retry,
    ChangePath,
    PreviewLegacy,
    KeepDesktop,
    Item(usize),
}

impl Hit {
    pub fn is_title(self) -> bool {
        matches!(
            self,
            Self::Title
                | Self::Folder
                | Self::Back
                | Self::Fold
                | Self::View
                | Self::Lock
                | Self::Menu
        )
    }
}

#[derive(Debug, Clone)]
pub struct Grid {
    pub width: i32,
    pub height: i32,
    pub dpi: i32,
    pub folded: bool,
    pub header: Option<R>,
    pub strip: Option<R>,
    pub tabs: Vec<(usize, R)>,
    pub back: Option<R>,
    pub folder: Option<R>,
    pub arrows: Option<[R; 2]>,
    pub area: R,
    pub count: usize,
    pub recovery: Option<[R; 2]>,
    pub legacy: bool,
    locked: bool,
}

impl Grid {
    fn regions(rect: R, dpi: i32, group: &Group, style: Style) -> (Option<R>, Option<R>, R) {
        let d = |n| scale(n, dpi);
        let width = rect.w;
        let height = rect.h;
        let margin = d(4);
        let full = R::new(0, 0, width, height);
        let mut body = full;
        let header = (group.folded || style.show_title).then(|| {
            let h = d(30.max(style.title_size + 12)).min(height);
            body.h -= h;
            if style.title_bottom {
                R::new(0, body.h, width, h)
            } else {
                body.y += h;
                R::new(0, 0, width, h)
            }
        });
        let strip = (group.tabs.len() > 1 && !group.folded).then(|| {
            let h = d(30.max(style.tab_size + 12)).min(body.h);
            let w = d(84).min(width / 3);
            match style.tab_position {
                TabEdge::Top => {
                    let bar = R::new(0, body.y, width, h);
                    // Keep the active underline clear of full-bleed icons and selection.
                    let reserved = (h + d(6)).min(body.h);
                    body.y += reserved;
                    body.h -= reserved;
                    bar
                }
                TabEdge::Bottom => {
                    body.h -= h;
                    R::new(0, body.bottom(), width, h)
                }
                TabEdge::Left => {
                    body.x += w;
                    body.w -= w;
                    R::new(0, body.y, w, body.h)
                }
                TabEdge::Right => {
                    body.w -= w;
                    R::new(body.right(), body.y, w, body.h)
                }
            }
        });
        let x = body.x.max(margin);
        let y = body.y.max(margin);
        let area = R::new(
            x,
            y,
            (body.right().min(width - margin) - x).max(0),
            (body.bottom().min(height - margin) - y).max(0),
        );
        (header, strip, area)
    }

    pub fn file_area(rect: R, dpi: i32, group: &Group, style: Style) -> R {
        Self::regions(rect, dpi, group, style).2
    }

    pub fn new(rect: R, dpi: i32, group: &Group, count: usize, style: Style) -> Self {
        let (header, strip, area) = Self::regions(rect, dpi, group, style);
        let mut grid = Self {
            width: rect.w,
            height: rect.h,
            dpi,
            folded: group.folded,
            header,
            strip,
            tabs: vec![],
            back: None,
            folder: None,
            arrows: None,
            area,
            count,
            recovery: None,
            legacy: false,
            locked: style.locked,
        };
        if let Some(bar) = strip {
            grid.arrange_tabs(bar, group, style);
        }
        grid
    }

    fn arrange_tabs(&mut self, bar: R, group: &Group, style: Style) {
        let vertical = matches!(style.tab_position, TabEdge::Left | TabEdge::Right);
        let along = |offset, length| {
            if vertical {
                R::new(bar.x, bar.y + offset, bar.w, length)
            } else {
                R::new(bar.x + offset, bar.y, length, bar.h)
            }
        };
        let length = if vertical { bar.h } else { bar.w };
        let pad = self.d(4);
        let available = (length - 2 * pad).max(0);
        let min_size = self
            .d(if vertical {
                30.max(style.tab_size + 12)
            } else {
                56
            })
            .max(1);
        let total = group.tabs.len();
        let (start, space, capacity) = if available / min_size < total as i32 {
            let arrow = self.d(22).min(available / 3);
            self.arrows = Some([along(pad, arrow), along(length - pad - arrow, arrow)]);
            let space = available - 2 * arrow;
            (pad + arrow, space, (space / min_size).max(1) as usize)
        } else {
            (pad, available, total)
        };
        let first = group.active / capacity * capacity;
        let visible = (total - first).min(capacity) as i32;
        let span = match style.tab_align {
            Align::Fill => space,
            _ => space.min(
                visible
                    * self.d(if vertical {
                        32.max(style.tab_size + 12)
                    } else {
                        84
                    }),
            ),
        };
        let offset = start
            + match style.tab_align {
                Align::Center => (space - span) / 2,
                Align::Right => space - span,
                _ => 0,
            };
        for i in 0..visible {
            let begin = i * span / visible;
            let end = (i + 1) * span / visible;
            self.tabs
                .push((first + i as usize, along(offset + begin, end - begin)));
        }
    }

    pub fn d(&self, n: i32) -> i32 {
        scale(n, self.dpi)
    }

    pub fn controls(&self, bar: R) -> [(Hit, R); 4] {
        let (pad, size) = if self.width < self.d(200) {
            (self.d(4), self.d(19))
        } else {
            (self.d(10), self.d(24))
        };
        let button = |x| R::new(x, bar.y, size, bar.h);
        [
            (Hit::Fold, button(pad)),
            (Hit::View, button(pad + size)),
            (Hit::Lock, button(self.width - pad - 2 * size)),
            (Hit::Menu, button(self.width - pad - size)),
        ]
    }

    pub fn place_title(
        &mut self,
        bar: R,
        measured: i32,
        folder: bool,
        nested: bool,
        align: Align,
    ) -> R {
        let inset = self.controls(bar)[1].1.right() + self.d(2);
        let prefix = if nested { self.d(28) } else { 0 };
        let icon = if folder { self.d(19) } else { 0 };
        let width = measured.min((self.width - 2 * inset - prefix - icon).max(0));
        let slack = self.width - prefix - icon - width;
        let start = match align {
            Align::Left => inset,
            Align::Right => slack - inset,
            _ => slack / 2,
        };
        self.back = nested.then(|| R::new(start, bar.y, self.d(23), bar.h));
        self.folder =
            folder.then(|| R::new(start + prefix - self.d(2), bar.y, icon + self.d(2), bar.h));
        R::new(start + prefix + icon, bar.y, width, bar.h)
    }

    pub fn adjacent_page(&self, next: bool, count: usize) -> Option<usize> {
        let edge = if next {
            self.tabs.last()?.0 + 1
        } else {
            self.tabs.first()?.0 + count - 1
        };
        Some(edge % count)
    }

    pub fn hit(&self, p: Point) -> Hit {
        let border = self.d(4);
        if !self.folded && !self.locked {
            let e = Edge {
                left: p.x < border,
                right: p.x >= self.width - border,
                top: p.y < border,
                bottom: p.y >= self.height - border,
            };
            if e.left || e.top || e.right || e.bottom {
                return Hit::Edge(e);
            }
        }
        if let Some(bar) = self.header.filter(|r| r.has(p)) {
            for (action, r) in self.controls(bar) {
                if r.has(p) {
                    return action;
                }
            }
            if self.back.is_some_and(|r| r.has(p)) {
                return Hit::Back;
            }
            if self.folder.is_some_and(|r| r.has(p)) {
                return Hit::Folder;
            }
            return Hit::Title;
        }
        for (i, r) in &self.tabs {
            if r.has(p) {
                return Hit::Tab(*i);
            }
        }
        if let Some([prev, next]) = self.arrows {
            if prev.has(p) {
                return Hit::Prev;
            }
            if next.has(p) {
                return Hit::Next;
            }
        }
        if let Some([retry, change]) = self.recovery {
            if retry.has(p) {
                return if self.legacy {
                    Hit::PreviewLegacy
                } else {
                    Hit::Retry
                };
            }
            if change.has(p) {
                return if self.legacy {
                    Hit::KeepDesktop
                } else {
                    Hit::ChangePath
                };
            }
        }
        Hit::Blank
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn group(tabs: usize, active: usize) -> Group {
        use crate::model::{Content, Tab};
        Group {
            id: 1,
            rect: screens()[0].place(R::new(0, 0, 320, 320)),
            folded: false,
            tabs: vec![Tab::new("Test".into(), Content::Links(vec![])); tabs],
            active,
        }
    }
    #[test]
    fn back_only_claims_title_space_in_subfolders() {
        for dpi in [96, 120, 144, 192, 240] {
            for (w, label, folder) in [
                (160, 500, true),
                (320, 36, true),
                (321, 36, false),
                (160, 0, false),
            ] {
                let mut grid = Grid::new(
                    R::new(0, 0, scale(w, dpi), scale(240, dpi)),
                    dpi,
                    &group(1, 0),
                    0,
                    Style::default(),
                );
                let bar = grid.header.unwrap();
                let title = grid.place_title(bar, scale(label, dpi), folder, true, Align::Center);
                let back = grid.back.unwrap();
                assert_eq!(grid.hit(back.center()), Hit::Back);
                assert_eq!(grid.folder.is_some(), folder);
                if let Some(icon) = grid.folder {
                    assert_eq!(grid.hit(icon.center()), Hit::Folder);
                    assert!(back.right() <= icon.x && icon.right() <= title.x);
                }
                let controls = grid.controls(bar);
                assert!(
                    controls[1].1.right() <= back.x
                        && back.right() <= title.x
                        && title.right() <= controls[2].1.x
                );
                assert!((grid.width - title.right() - back.x).abs() <= 1);
                grid.place_title(bar, scale(label, dpi), folder, false, Align::Center);
                assert_ne!(grid.hit(back.center()), Hit::Back);
                if let Some(icon) = grid.folder {
                    assert_eq!(grid.hit(icon.center()), Hit::Folder);
                } else {
                    assert_eq!(grid.hit(back.center()), Hit::Title);
                }
            }
        }
    }
    #[test]
    fn split_near_corner_keeps_distinct_titles_on_each_monitor() {
        for screen in screens() {
            let area = screen.area;
            let source = screen.place(R::new(area.right() - 900, area.bottom() - 650, 900, 650));
            let mut positions = std::collections::HashSet::new();
            for place in screen.cascade(&source, 6) {
                let frame = screen.frame(&place, false);
                assert_eq!(place.display, screen.name);
                assert!(area.has(Point::new(frame.x, frame.y)));
                assert!(frame.right() <= area.right() && frame.bottom() <= area.bottom());
                assert!(positions.insert((frame.x, frame.y)));
            }
        }
    }
    fn screens() -> Vec<Screen> {
        [
            ("primary", R::new(0, 0, 3072, 1824), 192),
            ("left", R::new(-1920, 231, 1920, 1032), 96),
        ]
        .map(|(name, area, dpi)| Screen {
            name: name.into(),
            area,
            full: area,
            dpi,
        })
        .into()
    }
    #[test]
    fn disconnect_and_reconnect_preserves_original_placement() {
        let screens = screens();
        let p = screens[1].place(R::new(-540, 469, 480, 300));
        assert_eq!(
            project(&screens, &p, false),
            (1, R::new(-540, 469, 480, 300))
        );
        let (_, fallback) = project(&screens[..1], &p, false);
        assert_eq!(fallback.right(), 3072);
        assert_eq!(fallback.h, 600);
        assert_eq!(project(&screens, &p, true).1, R::new(-540, 469, 480, 30));
        let target = Point::new(1204, 500);
        let moved = screens[0].dragged(&p, Point::new(30, 10), target, false);
        assert_eq!(
            project(&screens, &moved, false).1,
            R::new(1144, 480, 960, 600)
        );
        assert_eq!(nearest(&screens, Point::new(-220, 20)), 1);
    }
    #[test]
    fn tab_arrows_reveal_the_next_hidden_tab_and_wrap() {
        for active in 0..11 {
            let grid = Grid::new(
                R::new(0, 0, 270, 250),
                96,
                &group(11, active),
                0,
                Style::default(),
            );
            for next in [false, true] {
                let target = grid.adjacent_page(next, 11).unwrap();
                assert!(!grid.tabs.iter().any(|t| t.0 == target));
                let shifted = Grid::new(
                    R::new(0, 0, 270, 250),
                    96,
                    &group(11, target),
                    0,
                    Style::default(),
                );
                let back = shifted.adjacent_page(!next, 11).unwrap();
                assert!(grid.tabs.iter().any(|t| t.0 == back));
            }
        }
    }
    #[test]
    fn tabs_and_file_area_stay_distinct_at_mixed_dpi() {
        for dpi in [96, 120, 144, 192, 240] {
            let grid = Grid::new(
                R::new(0, 0, scale(370, dpi), scale(320, dpi)),
                dpi,
                &group(6, 4),
                120,
                Style::default(),
            );
            for &(i, r) in &grid.tabs {
                assert_eq!(grid.hit(r.center()), Hit::Tab(i));
            }
            let edge = grid.strip.unwrap().bottom();
            assert_eq!(grid.area.y - edge, grid.d(6));
            assert_eq!(grid.hit(Point::new(grid.d(24), edge)), Hit::Blank);
            let single = Grid::file_area(
                R::new(0, 0, grid.width, grid.height),
                dpi,
                &group(1, 0),
                Style::default(),
            );
            assert_eq!(grid.area.w, single.w);
            assert_eq!(grid.area.bottom(), single.bottom());
            assert_eq!(single.y, grid.header.unwrap().bottom());
            assert_eq!(grid.hit(Point::new(grid.d(24), grid.d(80))), Hit::Blank);
        }
    }

    #[test]
    fn hidden_title_releases_space_and_bottom_buttons_keep_their_order() {
        let r = R::new(0, 0, 500, 200);
        let style = Style {
            show_title: false,
            ..Default::default()
        };
        let hidden = Grid::new(r, 96, &group(1, 0), 10, style);
        assert_eq!(hidden.area, R::new(4, 4, 492, 192));
        assert_eq!(hidden.hit(Point::new(22, 15)), Hit::Blank);
        let style = Style {
            show_title: true,
            title_bottom: true,
            locked: true,
            ..style
        };
        let bottom = Grid::new(r, 96, &group(1, 0), 10, style);
        assert_eq!(bottom.area.bottom(), 170);
        for (x, hit) in [
            (22, Hit::Fold),
            (46, Hit::View),
            (250, Hit::Title),
            (454, Hit::Lock),
            (478, Hit::Menu),
        ] {
            assert_eq!(bottom.hit(Point::new(x, 185)), hit);
        }
        assert_eq!(bottom.hit(Point::new(1, 1)), Hit::Blank);
    }

    #[test]
    fn overflow_controls_and_active_tab_stay_outside_files_on_every_side() {
        for dpi in [96, 120, 144, 168, 192, 240] {
            for tab_position in [TabEdge::Top, TabEdge::Bottom, TabEdge::Left, TabEdge::Right] {
                for title_bottom in [true, false] {
                    let style = Style {
                        tab_position,
                        title_bottom,
                        ..Default::default()
                    };
                    let r = R::new(0, 0, scale(230, dpi), scale(130, dpi));
                    let g = Grid::new(r, dpi, &group(12, 8), 10, style);
                    let [prev, next] = g.arrows.unwrap();
                    assert_eq!(g.hit(prev.center()), Hit::Prev);
                    assert_eq!(g.hit(next.center()), Hit::Next);
                    assert!(g.tabs.iter().any(|(i, _)| *i == 8));
                    for &(i, tab) in &g.tabs {
                        assert_eq!(g.hit(tab.center()), Hit::Tab(i));
                        assert!(!g.area.has(tab.center()));
                    }
                    assert_eq!(g.hit(g.area.center()), Hit::Blank);
                    assert_eq!(g.hit(g.header.unwrap().center()), Hit::Title);
                }
            }
        }
    }
}
