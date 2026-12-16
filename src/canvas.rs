//! Draw only visible file tiles. The control retains selection, editing and Shell gestures.
mod target;

use crate::{assets::Bitmap, geometry::R, image::Image, preferences::Renderer};
use std::rc::Rc;
use target::Target;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::*,
        },
    },
};
use windows_numerics::Vector2;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Theme {
    pub dpi: i32,
    pub width: i32,
    pub height: i32,
    pub side: i32,
    pub compact: bool,
    pub font: String,
    pub size: i32,
    pub rgb: u32,
    pub shadow: bool,
    pub renderer: Renderer,
}

impl Theme {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.
    }
    fn caption_width(&self) -> f32 {
        let padding = if self.compact {
            self.side as f32 + 12. * self.scale()
        } else {
            3. * self.scale()
        };
        (self.width as f32 - padding).max(1.)
    }
    fn line(&self) -> f32 {
        self.size as f32 * self.scale() * (15.5 / 12.)
    }
}

impl Bitmap {
    unsafe fn upload(&self, target: &ID2D1RenderTarget) -> Result<ID2D1Bitmap> {
        target.CreateBitmap(
            D2D_SIZE_U {
                width: self.width as u32,
                height: self.height as u32,
            },
            Some(self.bgra.as_ptr().cast()),
            self.width as u32 * 4,
            &D2D1_BITMAP_PROPERTIES {
                pixelFormat: pixels(),
                dpiX: 96.,
                dpiY: 96.,
            },
        )
    }
}

struct Tile {
    key: usize,
    // Device-independent pixels are shared with the catalog. The visible
    // tile stays valid even after an eviction or a device reset.
    icon: Option<Rc<Bitmap>>,
    preview: bool,
    caption: Option<IDWriteTextLayout>,
    lines: u32,
    cached: Option<(Item, Image)>,
}

pub struct Canvas {
    theme: Theme,
    target: Target,
    write: IDWriteFactory,
    format: IDWriteTextFormat,
    first: usize,
    tiles: Vec<Option<Tile>>,
    spare: Vec<Image>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Item {
    pub selected: bool,
    pub hot: u8,
    pub focused: bool,
    pub editing: bool,
    pub cut: bool,
}

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let channel = |shift: u32| ((rgb >> shift) & 255) as f32 / 255.;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a,
    }
}
fn pixels() -> D2D1_PIXEL_FORMAT {
    D2D1_PIXEL_FORMAT {
        format: DXGI_FORMAT_B8G8R8A8_UNORM,
        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
    }
}

impl Canvas {
    pub unsafe fn new(theme: Theme) -> Result<Self> {
        // Each changed tile must cross back into the control's GDI DC. Avoid
        // opening a GPU device for small tiles or remote desktop sessions.
        let hardware = match theme.renderer {
            Renderer::Software => false,
            Renderer::Hardware => true,
            Renderer::Auto => {
                theme.width * theme.height >= 512 * 512
                    && windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                        windows::Win32::UI::WindowsAndMessaging::SM_REMOTESESSION,
                    ) == 0
            }
        };
        let target = match Target::new(hardware, theme.width, theme.height) {
            Ok(target) => target,
            Err(err) if hardware => {
                eprintln!("Direct3D unavailable, using Direct2D software: {err}");
                Target::new(false, theme.width, theme.height)?
            }
            Err(err) => return Err(err),
        };
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let size = theme.size as f32 * theme.scale();
        let format = write.CreateTextFormat(
            &HSTRING::from(&theme.font),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-CN"),
        )?;
        format.SetTextAlignment(if theme.compact {
            DWRITE_TEXT_ALIGNMENT_LEADING
        } else {
            DWRITE_TEXT_ALIGNMENT_CENTER
        })?;
        format.SetWordWrapping(if theme.compact {
            DWRITE_WORD_WRAPPING_NO_WRAP
        } else {
            DWRITE_WORD_WRAPPING_EMERGENCY_BREAK
        })?;
        format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, theme.line(), size)?;
        let ellipsis = write.CreateEllipsisTrimmingSign(&format)?;
        format.SetTrimming(
            &DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            },
            &ellipsis,
        )?;
        Ok(Self {
            theme,
            target,
            write,
            format,
            tiles: Vec::new(),
            first: 0,
            spare: Vec::new(),
        })
    }
    // Width changes are common during sizing. Reflow the retained glyphs
    // without opening another device or copying the icons from the catalog.
    pub unsafe fn reflow(&mut self, theme: &Theme) -> Result<bool> {
        if theme == &self.theme {
            return Ok(true);
        }
        if theme
            != &(Theme {
                width: theme.width,
                ..self.theme.clone()
            })
            || (theme.renderer == Renderer::Auto
                && (theme.width * theme.height >= 512 * 512)
                    != (self.theme.width * self.theme.height >= 512 * 512))
        {
            return Ok(false);
        }
        if self.target.hardware() {
            self.target = Target::new(true, theme.width, theme.height)?;
        }
        self.spare.clear();
        for tile in self.tiles.iter_mut().flatten() {
            tile.cached = None;
        }
        self.theme.width = theme.width;
        Ok(true)
    }

    pub fn backend(&self) -> &'static str {
        if self.target.hardware() {
            "hardware"
        } else {
            "software"
        }
    }
    fn capacity(&self) -> usize {
        let bytes = self.theme.width as usize * self.theme.height as usize * 4;
        (2 * 1024 * 1024 / bytes.max(1)).min(32)
    }
    pub fn begin_range(&mut self, first: usize, end: usize, changed: bool) {
        // The first few slots are cached. On upward scroll, a retained tile
        // can leave that budget without leaving the viewport. Reuse its DIB
        // for the new leading row, never its pixels or file identity.
        let count = end - first;
        let keep = self.capacity().min(count);
        let mut retained = 0;
        for (i, tile) in self.tiles.iter_mut().enumerate() {
            let Some(tile) = tile else { continue };
            if !changed && (first..first + keep).contains(&(self.first + i)) {
                retained += usize::from(tile.cached.is_some());
            } else if let Some((_, old)) = tile.cached.take() {
                self.spare.push(old);
            }
        }
        self.spare
            .truncate(keep - retained + usize::from(count > keep));
        if changed || first >= self.first + self.tiles.len() || end <= self.first {
            self.tiles.clear();
        } else if first > self.first {
            self.tiles.drain(..first - self.first);
        } else if first < self.first {
            // Keep the overlapping text layouts, Direct2D tiles and GDI buffers.
            self.tiles.truncate(end - self.first);
            self.tiles.resize_with(end - first, || None);
            self.tiles.rotate_right(self.first - first);
        }
        self.first = first;
        self.tiles.resize_with(end - first, || None);
    }
    pub unsafe fn prepare(
        &mut self,
        slot: usize,
        source: Option<&Rc<Bitmap>>,
        preview: bool,
        caption: impl FnOnce() -> Option<String>,
    ) -> Result<()> {
        let key = source.map_or(0, |i| Rc::as_ptr(i) as usize);
        let entry = self
            .tiles
            .get_mut(slot)
            .ok_or_else(|| Error::from(E_INVALIDARG))?;
        if entry
            .as_ref()
            .is_some_and(|t| t.key == key && t.preview == preview)
        {
            return Ok(());
        }
        let icon = source.cloned();
        if let Some(tile) = entry.as_mut() {
            tile.key = key;
            tile.icon = icon;
            tile.preview = preview;
            if let Some((_, old)) = tile.cached.take() {
                self.spare.push(old);
            }
        } else {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            let caption = if let Some(mut label) = caption() {
                let theme = &self.theme;
                let lines = if theme.compact {
                    1.
                } else {
                    // Break before short extensions in the layout only. Keep
                    // the editor and accessibility name unchanged.
                    if let Some((stem, ext)) = label.rsplit_once('.') {
                        if !stem.is_empty()
                            && !ext.is_empty()
                            && ext.len() <= 8
                            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
                        {
                            label.insert(stem.len(), '\u{200b}');
                        }
                    }
                    2.
                };
                let layout = self.write.CreateTextLayout(
                    &label.encode_utf16().collect::<Vec<_>>(),
                    &self.format,
                    theme.caption_width(),
                    lines * theme.line(),
                )?;
                layout.GetMetrics(&mut metrics)?;
                Some(layout)
            } else {
                None
            };
            *entry = Some(Tile {
                key,
                icon,
                preview,
                caption,
                lines: metrics.lineCount.min(2),
                cached: None,
            });
        }
        Ok(())
    }
    pub unsafe fn draw(&mut self, dc: HDC, index: usize, r: R, item: Item) -> Result<bool> {
        let Some(slot) = index.checked_sub(self.first) else {
            return Ok(false);
        };
        let capacity = self.capacity();
        let Some(Some(tile)) = self.tiles.get_mut(slot) else {
            return Ok(false);
        };
        if let Some((state, layer)) = &tile.cached {
            if *state == item {
                composite(layer, dc, r, item.cut)?;
                return Ok(true);
            }
        }
        let t = &self.theme;
        if let Some(layout) = &tile.caption {
            let width = t.caption_width();
            if layout.GetMaxWidth() != width {
                layout.SetMaxWidth(width)?;
                let mut metrics = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut metrics)?;
                tile.lines = metrics.lineCount.min(2);
            }
        }
        let mut layer = match tile
            .cached
            .take()
            .map(|(_, old)| old)
            .or_else(|| self.spare.pop())
        {
            Some(old) => old,
            None => Image::new(t.width, t.height)?,
        };
        if let Err(err) = paint(&self.target, t, tile, item, &mut layer) {
            // Recreate on the same frame. Nothing retained by a tile belongs
            // to the old target, so a device reset doesn't disturb selection.
            eprintln!(
                "Direct2D {} failed, recreating software target: {err}",
                if self.target.hardware() {
                    "hardware"
                } else {
                    "software"
                }
            );
            self.target = Target::new(false, t.width, t.height)?;
            paint(&self.target, t, tile, item, &mut layer)?;
        }
        composite(&layer, dc, r, item.cut)?;
        if slot < capacity && !item.editing {
            tile.cached = Some((item, layer));
        } else {
            self.spare.push(layer);
        }
        Ok(true)
    }
}

unsafe fn paint(
    output: &Target,
    t: &Theme,
    tile: &Tile,
    item: Item,
    layer: &mut Image,
) -> Result<()> {
    let s = t.scale();
    let side = t.side as f32;
    let w = t.width as f32;
    let h = t.height as f32;
    let target = &output.surface;
    let brush = &output.brush;
    let bitmap = tile
        .icon
        .as_ref()
        .map(|icon| icon.upload(target))
        .transpose()?;
    output.begin(layer)?;
    let top = if t.compact { (h - side) / 2. } else { 2. * s }.round();
    let baseline = if t.compact {
        (h - t.line()) / 2.
    } else {
        top + side + 2. * s
    }
    .round();
    if item.selected || item.hot != 0 || item.focused {
        let bottom = if t.compact {
            h - s
        } else if tile.lines == 0 {
            top + side + 2. * s
        } else {
            baseline + tile.lines as f32 * t.line() + 2. * s
        };
        let rect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: s,
                top: if t.compact { s } else { 0.5 * s },
                right: w - s,
                bottom: bottom.min(h - 0.5 * s),
            },
            radiusX: 3. * s,
            radiusY: 3. * s,
        };
        let hot = f32::from(item.hot) / 255.;
        let (rgb, a) = if item.selected {
            (0x73baff, 0.31 + 0.11 * hot)
        } else {
            (0xffffff, 0.15 * hot)
        };
        brush.SetColor(&color(rgb, a));
        target.FillRoundedRectangle(&rect, brush);
        let border = if item.focused {
            0.90
        } else if item.selected {
            0.52
        } else {
            0.52 * hot
        };
        brush.SetColor(&color(
            if item.selected { 0xbfe5ff } else { 0xffffff },
            border,
        ));
        target.DrawRoundedRectangle(&rect, brush, (0.65 * s).max(1.), None);
    }
    if let Some(icon) = bitmap {
        let size = icon.GetSize();
        let fit = side / size.width.max(size.height);
        let ratio = if tile.preview { fit } else { fit.min(1.) };
        let width = (size.width * ratio).round();
        let height = (size.height * ratio).round();
        let left = if t.compact {
            3. * s + (side - width) / 2.
        } else {
            (w - width) / 2.
        }
        .round();
        let y = top + ((side - height) / 2.).round();
        target.DrawBitmap(
            &icon,
            Some(&D2D_RECT_F {
                left,
                top: y,
                right: left + width,
                bottom: y + height,
            }),
            1.,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        );
    }
    if !item.editing {
        if let Some(label) = &tile.caption {
            let x = if t.compact {
                side + 7. * s
            } else {
                (w - label.GetMaxWidth()) / 2.
            }
            .round();
            let draw = |dx: f32, dy: f32, rgb, alpha| {
                brush.SetColor(&color(rgb, alpha));
                target.DrawTextLayout(
                    Vector2 {
                        X: x + dx,
                        Y: baseline + dy,
                    },
                    label,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            };
            if t.shadow {
                let shift = (s * 0.6).round().max(1.);
                draw(0., shift, 0x080d18, 0.9);
                draw(shift, shift, 0x080d18, 0.55);
                draw(-shift, 0., 0x080d18, 0.45);
            }
            draw(0., 0., t.rgb, 1.);
        }
    }
    output.finish(layer)
}

unsafe fn composite(layer: &Image, dc: HDC, r: R, cut: bool) -> Result<()> {
    AlphaBlend(
        dc,
        r.x,
        r.y,
        layer.w,
        layer.h,
        layer.dc,
        0,
        0,
        layer.w,
        layer.h,
        BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: if cut { 128 } else { 255 },
            AlphaFormat: 1,
        },
    )
    .ok()
}

#[cfg(test)]
unsafe fn test_canvas(renderer: Renderer) -> Result<Canvas> {
    Canvas::new(Theme {
        dpi: 96,
        width: 100,
        height: 90,
        side: 48,
        compact: false,
        font: "Microsoft YaHei UI".into(),
        size: 12,
        rgb: 0xffffff,
        shadow: true,
        renderer,
    })
}

#[test]
fn scrolling_preserves_only_overlapping_tiles_in_both_directions() -> Result<()> {
    unsafe {
        let mut canvas = test_canvas(Renderer::Software)?;
        let mut previous = 0..0;
        for range in [10..20, 13..24, 5..18, 8..12, 12..14, 3..15, 0..0] {
            canvas.begin_range(range.start, range.end, false);
            for (slot, index) in range.clone().enumerate() {
                let old = canvas.tiles[slot].as_ref().map(|tile| tile.key);
                assert_eq!(old, previous.contains(&index).then_some(index));
                canvas.prepare(slot, None, false, || None)?;
                canvas.tiles[slot].as_mut().unwrap().key = index;
            }
            previous = range;
        }
        Ok(())
    }
}

#[test]
fn failed_target_recovers_the_same_icon_and_label_without_another_catalog_read() -> Result<()> {
    unsafe {
        let mut canvas = test_canvas(Renderer::Hardware)?;
        let icon = Rc::new(Bitmap {
            width: 32,
            height: 32,
            bgra: vec![0xffde8024; 32 * 32],
        });
        canvas.begin_range(0, 1, true);
        canvas.prepare(0, Some(&icon), false, || Some("Long 文件名.txt".into()))?;
        drop(icon);
        let mut dst = Image::new(100, 90)?;
        dst.pixels().fill(0x00233355);
        let item = Item {
            selected: true,
            hot: 0,
            focused: true,
            editing: false,
            cut: false,
        };
        // A second BeginDraw makes EndDraw report an error. This exercises
        // recovery without resetting the machine's display adapter.
        canvas.target.begin(&dst)?;
        assert!(canvas.draw(dst.dc, 0, R::new(0, 0, 100, 90), item)?);
        assert_eq!(canvas.backend(), "software");
        let pixels = dst.copy().bgra;
        assert_eq!(pixels[25 * 100 + 50] & 0xffffff, 0xde8024);
        assert_eq!(pixels[0] & 0xffffff, 0x233355);
        assert!(pixels[54 * 100..]
            .iter()
            .any(|&pixel| pixel & 0xffffff == 0xffffff));
        Ok(())
    }
}
