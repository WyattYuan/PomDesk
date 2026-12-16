use super::*;
use crate::ui::icons::{CHECK, CHEVRON_RIGHT};
use image::{stamp, Image};

fn blend(dst: u32, src: u32, a: u32) -> u32 {
    let channel = |shift: u32| {
        let d = (dst >> shift) & 255;
        let s = (src >> shift) & 255;
        ((d * (255 - a) + s * a + 127) / 255) << shift
    };
    channel(16) | channel(8) | channel(0)
}

pub(super) unsafe fn draw(
    menu: &Menu,
    style: Style,
    hot: Option<usize>,
    acrylic: bool,
) -> Result<Image> {
    let px = |n| style.px(n);
    let (background, text, muted, hover, edge, line) = if style.dark {
        (0x242426, 0xf1f1f3, 0x929297, 0x39393c, 0x49494b, 0x414144)
    } else {
        (0xfcfcfd, 0x202124, 0x8b8c90, 0xeaeaec, 0xd5d5d7, 0xe3e3e5)
    };
    let mut image = Image::new(menu.width, menu.height)?;
    let bounds = R::new(0, 0, menu.width, menu.height);
    image.fill(bounds, 0, edge, 256);
    image.fill(bounds.inset(1), px(8) - 1, background, 256);
    let font = CreateFontW(
        -px(14),
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        0,
        w!("Microsoft YaHei UI"),
    );
    if font.is_invalid() {
        return Err(Error::from_thread());
    }
    let dc = image.dc;
    let previous = SelectObject(dc, font.into());
    SetBkMode(dc, TRANSPARENT);
    for (i, row) in menu.rows.iter().enumerate() {
        if matches!(row.target, Target::Separator) {
            image.fill(
                R::new(px(14), row.y + row.height / 2, menu.width - 2 * px(14), 1),
                0,
                line,
                256,
            );
            continue;
        }
        if Some(i) == hot {
            image.fill(
                R::new(px(7), row.y, menu.width - 2 * px(7), row.height),
                px(10),
                hover,
                256,
            );
        }
        let color: u32 = if row.enabled { text } else { muted };
        SetTextColor(dc, COLORREF(color.swap_bytes() >> 8));
        let mut rect = RECT {
            left: px(41),
            top: row.y,
            right: menu.width - px(32),
            bottom: row.y + row.height,
        };
        DrawTextW(
            dc,
            &mut row.text.encode_utf16().collect::<Vec<_>>(),
            &mut rect,
            DT_LEFT | DT_NOPREFIX | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
    }
    SelectObject(dc, previous);
    let _ = DeleteObject(font.into());

    let _ = GdiFlush();
    let buffer = image.pixels();
    for row in &menu.rows {
        let color = if row.enabled { text } else { muted };
        let center = row.y + row.height / 2;
        if let Some(icon) = row.icon {
            stamp(
                buffer,
                menu.width,
                icon,
                Point::new(px(24), center),
                px(16),
                color,
            );
        }
        if matches!(row.target, Target::Child(_)) {
            stamp(
                buffer,
                menu.width,
                CHEVRON_RIGHT,
                Point::new(menu.width - px(24), center),
                px(15),
                color,
            );
        } else if row.checked {
            let x = if row.icon.is_some() {
                menu.width - px(24)
            } else {
                px(24)
            };
            stamp(
                buffer,
                menu.width,
                CHECK,
                Point::new(x, center),
                px(16),
                color,
            );
        }
    }
    // GDI does not preserve the alpha channel. DWM expects premultiplied BGRA.
    let alpha = if style.dark { 232 } else { 244 };
    let tinted = (alpha << 24) | blend(0, background, alpha);
    for p in buffer {
        if acrylic && *p == background {
            *p = tinted;
        } else {
            *p |= 0xff000000;
        }
    }
    Ok(image)
}
