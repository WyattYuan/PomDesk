use crate::{
    geometry::*,
    host::Dest,
    image::{Image, Label},
    model::{Group, Tab},
    preferences::{Edge as TabEdge, Fonts, Style},
};
use std::path::Path;

#[derive(Clone, Copy, Default, Debug)]
pub struct Interaction {
    pub hover: Hit,
    pub folder_pressed: bool,
    pub target: Option<Dest>,
    pub buttons: u8,
}

#[derive(Clone, Copy)]
pub enum Notice<'a> {
    Message(&'a str),
    Unavailable(&'a str),
    Legacy(&'a str),
}

pub struct Scene<'a> {
    pub frame: R,
    pub screen: &'a Screen,
    pub wallpaper: Option<&'a Image>,
    pub picture: Option<&'a Image>,
    pub group: &'a Group,
    pub tabs: &'a [Tab],
    pub state: Interaction,
    pub style: Style,
    pub fonts: &'a Fonts,
    pub nested: bool,
    pub mapped: bool,
    pub count: usize,
    pub notice: Option<Notice<'a>>,
}

pub fn window_alpha(wallpaper: Option<&Image>, style: Style, hovered: bool) -> u8 {
    if hovered && style.hover_visible {
        return 255;
    }
    let mut alpha = style.whole_opacity.clamp(0, 100) * 255 / 100;
    if wallpaper.is_some_and(crate::wallpaper::live) {
        // Live wallpaper uses a constant translucent base. The background
        // slider changes the tint alone, never file contrast or hit testing.
        alpha = alpha * 90 / 100;
    }
    alpha.max(1) as u8
}

pub unsafe fn drag_hint(
    icon: Option<&Image>,
    caption: &str,
    dpi: i32,
) -> windows::core::Result<Image> {
    let d = |n| scale(n, dpi);
    let width = (caption.chars().count() as i32 * 12 + 52).clamp(110, 320);
    let bounds = R::new(0, 0, d(width), d(36));
    let mut image = Image::new(bounds.w, bounds.h)?;
    image.fill(bounds, 0, 0x33373d, 256);
    let text_area = if let Some(icon) = icon {
        icon.icon(image.dc, d(7), d(6), d(24));
        R::new(d(32), 0, bounds.w - d(38), bounds.h)
    } else {
        bounds
    };
    Label::new("Microsoft YaHei UI", d(12), 0xffffff, true).draw(&mut image, caption, text_area);
    Ok(image)
}
pub fn filename(p: &Path) -> String {
    let display = if p
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url"))
    {
        p.file_stem()
    } else {
        p.file_name()
    };
    display
        .unwrap_or(p.as_os_str())
        .to_string_lossy()
        .into_owned()
}
pub unsafe fn render(out: &mut Image, scene: Scene<'_>) -> Grid {
    let mut grid = Grid::new(
        scene.frame,
        scene.screen.dpi,
        scene.group,
        scene.count,
        scene.style,
    );
    out.panel(
        scene.wallpaper,
        scene.picture,
        scene.frame,
        scene.screen,
        scene.style,
    );
    if let Some(header) = grid.header {
        title_bar(out, &scene, &mut grid, header);
    }
    if grid.strip.is_some() {
        tab_strip(out, &scene, &grid);
    }
    if !grid.folded && grid.count == 0 {
        if let Some(notice) = scene.notice {
            status(out, &scene, &mut grid, notice);
        }
    }
    if let Some(target) = scene.state.target.filter(|t| t.id == scene.group.id) {
        let r = grid
            .tabs
            .iter()
            .find(|(i, _)| *i == target.tab)
            .map(|(_, r)| *r)
            .or(grid.header)
            .unwrap_or(grid.area);
        out.fill(
            R::new(
                r.x + grid.d(5),
                r.bottom() - grid.d(3),
                r.w - grid.d(10),
                grid.d(2),
            ),
            grid.d(1),
            0xb7ffe0,
            245,
        );
    }
    grid
}

unsafe fn title_bar(out: &mut Image, scene: &Scene<'_>, grid: &mut Grid, bar: R) {
    let style = scene.style;
    let tab = scene.group.current();
    let folder = style.folder_icon && scene.mapped;
    let font = Label::new(
        &scene.fonts.title,
        grid.d(style.title_size).min(bar.h * 3 / 4),
        style.title_color,
        style.title_shadow,
    );
    let title = grid.place_title(
        bar,
        font.measure(out.dc, &tab.title),
        folder,
        scene.nested,
        style.title_align,
    );
    let d = |n| grid.d(n);
    if let Some(back) = grid.back {
        button(out, grid, scene, Hit::Back, back, 255);
    }
    if let Some(icon) = grid.folder {
        let x = title.x - d(19);
        // Center the tint on the glyph without shrinking the clickable title gap.
        let tint = R::new(x - d(2), icon.y, d(18), icon.h);
        button(out, grid, scene, Hit::Folder, tint, 255);
        let y = bar.center().y;
        out.fill(R::new(x, y - d(6), d(6), d(4)), d(1), 0xf5b525, 256);
        out.fill(R::new(x, y - d(5), d(14), d(9)), d(1), 0xffdf86, 256);
        out.fill(R::new(x, y - d(4), d(14), d(9)), d(1), 0xffca2a, 256);
    }
    font.draw(out, &tab.title, title);
    if scene.state.buttons > 0 {
        for (action, r) in grid.controls(bar) {
            button(out, grid, scene, action, r, scene.state.buttons);
        }
    }
}

unsafe fn button(
    out: &mut Image,
    grid: &Grid,
    scene: &Scene<'_>,
    action: Hit,
    rect: R,
    opacity: u8,
) {
    let center = rect.center();
    let alpha = u32::from(opacity);
    if action == scene.state.hover {
        let size = grid.d(21).min(rect.w).min(rect.h);
        let tint = if action == Hit::Folder && scene.state.folder_pressed {
            88
        } else {
            45
        };
        out.fill(
            R::new(center.x - size / 2, center.y - size / 2, size, size),
            grid.d(5),
            0xffffff,
            alpha * tint / 255,
        );
    }
    let stroke = grid.d(1).max(1);
    let align = (stroke % 2) as f32 * 0.5;
    let point = |x, y| {
        (
            (center.x + grid.d(x)) as f32 + align,
            (center.y + grid.d(y)) as f32 + align,
        )
    };
    let mut line = |x, y, u, v| {
        out.stroke(
            point(x, y),
            point(u, v),
            stroke as f32,
            0xffffff,
            alpha * 225 / 255,
        );
    };
    match action {
        Hit::Back => {
            line(-6, -5, -6, 5);
            line(-3, 0, 6, 0);
            line(-3, 0, 1, -4);
            line(-3, 0, 1, 4);
        }
        Hit::Fold => {
            let dir = if grid.folded { -1 } else { 1 };
            line(-6, 3 * dir, 0, -3 * dir);
            line(0, -3 * dir, 6, 3 * dir);
        }
        Hit::View if scene.group.current().compact => {
            for x in [-6, 1] {
                for y in [-6, 1] {
                    line(x, y, x + 5, y);
                    line(x, y + 5, x + 5, y + 5);
                    line(x, y, x, y + 5);
                    line(x + 5, y, x + 5, y + 5);
                }
            }
        }
        Hit::View => {
            for y in [-5, 0, 5] {
                line(-7, y, -5, y);
                line(-2, y, 6, y);
            }
        }
        Hit::Lock => {
            line(-5, -1, 5, -1);
            line(-5, 5, 5, 5);
            line(-5, -1, -5, 5);
            line(5, -1, 5, 5);
            let left = if scene.style.locked { -3 } else { 0 };
            line(left, -1, left, -5);
            line(left, -5, left + 6, -5);
            line(
                left + 6,
                -5,
                left + 6,
                if scene.style.locked { -1 } else { -4 },
            );
        }
        Hit::Menu => {
            for y in [-5, 0, 5] {
                line(-6, y, 6, y);
            }
        }
        Hit::Prev | Hit::Next => {
            let dir = if action == Hit::Prev { -1 } else { 1 };
            if matches!(scene.style.tab_position, TabEdge::Left | TabEdge::Right) {
                line(-4, -2 * dir, 0, 2 * dir);
                line(0, 2 * dir, 4, -2 * dir);
            } else {
                line(-2 * dir, -4, 2 * dir, 0);
                line(2 * dir, 0, -2 * dir, 4);
            }
        }
        _ => {}
    }
}

unsafe fn tab_strip(out: &mut Image, scene: &Scene<'_>, grid: &Grid) {
    let d = |n| grid.d(n);
    let style = scene.style;
    let font = Label::new(
        &scene.fonts.tab,
        d(style.tab_size),
        style.tab_color,
        style.tab_shadow,
    );
    if let Some([prev, next]) = grid.arrows {
        button(out, grid, scene, Hit::Prev, prev, 255);
        button(out, grid, scene, Hit::Next, next, 255);
    }
    for &(i, r) in &grid.tabs {
        if scene.state.hover == Hit::Tab(i)
            || scene
                .state
                .target
                .is_some_and(|t| t.id == scene.group.id && t.tab == i)
        {
            out.fill(r.inset(d(2)), d(6), 0xffffff, 35);
        }
        if i == scene.group.active {
            let pad = d(5);
            let weight = d(1).max(1);
            let indicator = match style.tab_position {
                TabEdge::Top => R::new(r.x + pad, r.bottom() - weight, r.w - 2 * pad, weight),
                TabEdge::Bottom => R::new(r.x + pad, r.y, r.w - 2 * pad, weight),
                TabEdge::Left => R::new(r.right() - weight, r.y + pad, weight, r.h - 2 * pad),
                TabEdge::Right => R::new(r.x, r.y + pad, weight, r.h - 2 * pad),
            };
            out.fill(indicator, weight / 2, style.tab_color, 135);
        }
        if let Some(tab) = scene.tabs.get(i) {
            font.draw(out, &tab.title, R::new(r.x + d(4), r.y, r.w - d(8), r.h));
        }
    }
}

unsafe fn status(out: &mut Image, scene: &Scene<'_>, grid: &mut Grid, notice: Notice<'_>) {
    let dpi = grid.dpi;
    let d = |n| scale(n, dpi);
    let area = grid.area;
    let center = area.center();
    let label = Label::new(
        &scene.fonts.label,
        d(12),
        scene.style.label_color,
        scene.style.label_shadow,
    );
    let line_height = area.h.min(d(24));
    let mut line = R::new(area.x, center.y - line_height / 2, area.w, line_height);
    let message = match notice {
        Notice::Message(message) => message,
        Notice::Unavailable(message) | Notice::Legacy(message) => {
            grid.legacy = matches!(notice, Notice::Legacy(_));
            let gap = d(6);
            let h = area.h.min(d(26));
            let stacked = area.w < d(136) && area.h >= d(86);
            let w = if stacked { area.w } else { (area.w - gap) / 2 }.min(d(76));
            let total = if stacked { 2 * h + gap } else { h };
            let icon = !grid.legacy && area.h >= total + d(64) && area.w >= d(40);
            let leading = if icon { d(55) } else { d(24) };
            let y = center.y + (area.h - total).min(leading) / 2 - total / 2;
            let (retry, change) = if stacked {
                (
                    R::new(center.x - w / 2, y, w, h),
                    R::new(center.x - w / 2, y + h + gap, w, h),
                )
            } else {
                (
                    R::new(center.x - gap / 2 - w, y, w, h),
                    R::new(center.x + gap - gap / 2, y, w, h),
                )
            };
            let (retry_name, change_name) = if grid.legacy {
                if w < d(62) {
                    ("预览", "保留")
                } else {
                    ("预览迁移", "留在桌面")
                }
            } else if w < d(60) {
                ("重连", "改路径")
            } else {
                ("重新连接", "修改路径")
            };
            grid.recovery = Some([retry, change]);
            for (action, rect, title) in [
                (
                    if grid.legacy {
                        Hit::PreviewLegacy
                    } else {
                        Hit::Retry
                    },
                    retry,
                    retry_name,
                ),
                (
                    if grid.legacy {
                        Hit::KeepDesktop
                    } else {
                        Hit::ChangePath
                    },
                    change,
                    change_name,
                ),
            ] {
                let hover = scene.state.hover == action;
                out.fill(rect, d(6), 0xffffff, if hover { 68 } else { 35 });
                label.draw(out, title, rect);
            }
            line.h = (y - gap - area.y).clamp(0, d(22));
            line.y = y - gap - line.h;
            if icon {
                let width = out.w;
                let _ = windows::Win32::Graphics::Gdi::GdiFlush();
                crate::image::stamp(
                    out.pixels(),
                    width,
                    crate::ui::icons::UNPLUG,
                    Point::new(center.x, line.y - d(17)),
                    d(23),
                    0xced3db,
                );
            }
            message
        }
    };
    if line.h >= d(16) {
        line.x += d(5);
        line.w -= d(10);
        label.draw(out, message, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Content;

    #[test]
    fn title_hover_reveals_four_controls_without_shifting_name_or_back_arrow() {
        unsafe {
            let frame = R::new(0, 0, 420, 130);
            let screen = Screen {
                name: "lab".into(),
                area: frame,
                full: frame,
                dpi: 96,
            };
            let group = Group {
                id: 1,
                rect: screen.place(frame),
                folded: false,
                active: 0,
                tabs: vec![Tab::new("文件夹".into(), Content::Links(Vec::new()))],
            };
            let fonts = Fonts::default();
            let draw = |buttons| {
                let mut image = Image::new(frame.w, frame.h).unwrap();
                let scene = Scene {
                    frame,
                    screen: &screen,
                    wallpaper: None,
                    picture: None,
                    group: &group,
                    tabs: &group.tabs,
                    fonts: &fonts,
                    state: Interaction {
                        folder_pressed: false,
                        hover: if buttons == 0 { Hit::Blank } else { Hit::Title },
                        buttons,
                        target: None,
                    },
                    style: Style {
                        border: false,
                        opacity: 100,
                        title_color: 0xff0000,
                        ..Default::default()
                    },
                    nested: true,
                    mapped: true,
                    count: 0,
                    notice: Some(Notice::Unavailable("离线")),
                };
                let grid = render(&mut image, scene);
                (grid, image.copy().bgra)
            };
            let (idle, before) = draw(0);
            let (hot, after) = draw(255);
            let back = idle.back.unwrap();
            assert_eq!(hot.back, Some(back));
            assert_eq!(hot.hit(back.center()), Hit::Back);
            let region = |pixels: &[u32], r: R| {
                (r.y..r.bottom())
                    .flat_map(|y| {
                        pixels[(y * frame.w + r.x) as usize..(y * frame.w + r.right()) as usize]
                            .iter()
                            .copied()
                    })
                    .collect::<Vec<_>>()
            };
            let center = R::new(60, 0, 300, 30);
            assert_eq!(region(&before, center), region(&after, center));
            assert!(region(&before, center)
                .iter()
                .any(|p| p & 0xffffff == 0xff0000));
            assert!(region(&before, back).iter().any(|p| p & 0xffffff != 0));
            for (action, r) in hot.controls(hot.header.unwrap()) {
                assert_eq!(hot.hit(r.center()), action);
                assert_ne!(region(&before, r), region(&after, r));
            }
            let [retry, change] = hot.recovery.unwrap();
            assert_eq!(hot.hit(retry.center()), Hit::Retry);
            assert_eq!(hot.hit(change.center()), Hit::ChangePath);
        }
    }
}
