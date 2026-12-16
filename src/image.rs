use crate::{
    assets::Bitmap,
    geometry::{Point, R},
};
use std::{mem::size_of, ptr::null_mut};
use windows::{
    core::*,
    Win32::{Foundation::*, Graphics::Gdi::*},
};
pub struct Image {
    pub dc: HDC,
    pub w: i32,
    pub h: i32,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
}
pub struct MenuIcon(pub HBITMAP);
impl Drop for MenuIcon {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}
impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            let _ = DeleteDC(self.dc);
        }
    }
}
impl Image {
    pub unsafe fn new(w: i32, h: i32) -> Result<Self> {
        if w <= 0 || h <= 0 || w.checked_mul(h).is_none_or(|size| size > 64 * 1024 * 1024) {
            return Err(Error::from(E_INVALIDARG));
        }
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Err(Error::from_thread());
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as _,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut addr = null_mut();
        let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut addr, None, 0) {
            Ok(b) => b,
            Err(e) => {
                let _ = DeleteDC(dc);
                return Err(e);
            }
        };
        let old = SelectObject(dc, bitmap.into());
        Ok(Self {
            dc,
            w,
            h,
            bitmap,
            old,
            bits: addr.cast(),
        })
    }

    pub unsafe fn list_bitmap(source: Option<&Image>, size: i32) -> Result<MenuIcon> {
        let mut image = Self::new(size, size)?;
        image.pixels().fill(0);
        if let Some(src) = source {
            let side = src.w.max(src.h).min(size);
            src.icon(image.dc, (size - side) / 2, (size - side) / 2, side);
            let _ = GdiFlush();
        }
        Ok(MenuIcon(std::mem::take(&mut image.bitmap)))
    }
    pub unsafe fn from_bitmap(b: Bitmap) -> Result<Self> {
        Self::from_pixels(&b)
    }
    pub unsafe fn from_pixels(b: &Bitmap) -> Result<Self> {
        let mut im = Self::new(b.width, b.height)?;
        im.pixels().copy_from_slice(&b.bgra);
        Ok(im)
    }
    pub unsafe fn copy(&mut self) -> Bitmap {
        let _ = GdiFlush();
        Bitmap {
            width: self.w,
            height: self.h,
            bgra: self.pixels().to_vec(),
        }
    }
    pub unsafe fn frost(&mut self, dpi: i32) {
        let w = self.w;
        let h = self.h;
        let _ = GdiFlush();
        let px = self.pixels();
        let mut tmp = vec![0; px.len()];
        let r = (dpi + 24) / 48;
        for _ in 0..3 {
            pass(px, &mut tmp, w, h, r);
            pass(&tmp, px, h, w, r);
        }
    }
    pub(crate) unsafe fn pixels(&mut self) -> &mut [u32] {
        std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
    }
    pub unsafe fn fill(&mut self, r: R, round: i32, col: u32, alpha: u32) {
        let w = self.w;
        let h = self.h;
        let radius = round.min(r.w / 2).min(r.h / 2).max(0);
        let _ = GdiFlush();
        let px = self.pixels();
        for y in r.y.max(0)..r.bottom().min(h) {
            let d = (radius - (y - r.y).min(r.bottom() - 1 - y)).max(0) as f32;
            let inset = if d <= 0. {
                0
            } else {
                let rr = radius as f32;
                (rr - (rr * rr - (d - 0.5) * (d - 0.5)).sqrt()).round() as i32
            };
            let left = (r.x + inset).max(0);
            let right = (r.right() - inset).min(w);
            if left >= right {
                continue;
            }
            for p in &mut px[(y * w + left) as usize..(y * w + right) as usize] {
                *p = blend(*p, col, alpha)
            }
        }
    }

    pub unsafe fn panel(
        &mut self,
        source: Option<&Image>,
        picture: Option<&Image>,
        frame: R,
        screen: &crate::geometry::Screen,
        style: crate::preferences::Style,
    ) {
        let d = |n| crate::geometry::scale(n, screen.dpi);
        let opacity = (style.opacity.clamp(0, 100) * 256 + 50) as u32 / 100;
        let area = screen.area;
        let w = self.w;
        let h = self.h;
        let fallback = 0x38434b;
        SetStretchBltMode(self.dc, HALFTONE);
        let _ = SetBrushOrgEx(self.dc, 0, 0, None);
        if opacity < 256 {
            let copied = source.is_some_and(|src| {
                StretchBlt(
                    self.dc,
                    area.x - frame.x,
                    area.y - frame.y,
                    area.w,
                    area.h,
                    Some(src.dc),
                    0,
                    0,
                    src.w,
                    src.h,
                    SRCCOPY,
                )
                .as_bool()
            });
            if !copied {
                let _ = GdiFlush();
                self.pixels().fill(fallback);
            }
        }
        let _ = GdiFlush();
        if opacity == 256 {
            self.pixels().fill(style.background_color & 0xffffff);
        } else if opacity > 0 && picture.is_none() {
            for p in self.pixels() {
                *p = blend(*p, style.background_color, opacity);
            }
        }
        if let Some(pic) = picture.filter(|_| opacity > 0) {
            let scale = (w as f64 / pic.w as f64).max(h as f64 / pic.h as f64);
            let sw = (w as f64 / scale).round().max(1.) as i32;
            let sh = (h as f64 / scale).round().max(1.) as i32;
            let _ = AlphaBlend(
                self.dc,
                0,
                0,
                w,
                h,
                pic.dc,
                (pic.w - sw) / 2,
                (pic.h - sh) / 2,
                sw,
                sh,
                BLENDFUNCTION {
                    SourceConstantAlpha: opacity.min(255) as u8,
                    ..Default::default()
                },
            );
        }
        if style.border && style.border_opacity > 0 {
            self.border(
                d(style.radius),
                d(1).max(1),
                (style.border_opacity.clamp(0, 100) * 256) as u32 / 100,
            );
        }
    }

    unsafe fn border(&mut self, radius: i32, stroke: i32, opacity: u32) {
        let w = self.w;
        let h = self.h;
        let radius = radius.clamp(0, w.min(h) / 2);
        let _ = GdiFlush();
        let px = self.pixels();
        for y in 0..h {
            let row = &mut px[(y * w) as usize..((y + 1) * w) as usize];
            let distance = y.min(h - y - 1);
            if distance < stroke {
                for p in row {
                    *p = blend(*p, 0xffffff, opacity);
                }
                continue;
            }
            let inner = (radius - stroke).max(0) as f32;
            let dy = (radius - distance).max(0) as f32;
            let inset = if dy > 0. {
                radius as f32 - (inner * inner - (dy - 0.5).powi(2)).max(0.).sqrt()
            } else {
                stroke as f32
            };
            // The window region clips the outer edge. Antialias the inner curve.
            let span = (inset.ceil() as usize).min(row.len() / 2);
            for x in 0..span {
                let alpha = (opacity as f32 * (inset - x as f32).min(1.)).round() as u32;
                let end = row.len() - 1 - x;
                row[x] = blend(row[x], 0xffffff, alpha);
                row[end] = blend(row[end], 0xffffff, alpha);
            }
        }
    }
    pub unsafe fn stroke(
        &mut self,
        start: (f32, f32),
        end: (f32, f32),
        width: f32,
        color: u32,
        alpha: u32,
    ) {
        let (x, y) = start;
        let (dx, dy) = (end.0 - x, end.1 - y);
        let span = dx * dx + dy * dy;
        let half = (width + 1.) / 2.;
        let left = ((x.min(end.0) - half).floor() as i32).max(0);
        let top = ((y.min(end.1) - half).floor() as i32).max(0);
        let right = ((x.max(end.0) + half).ceil() as i32).min(self.w);
        let bottom = ((y.max(end.1) + half).ceil() as i32).min(self.h);
        let stride = self.w;
        let _ = GdiFlush();
        let pixels = self.pixels();
        for row in top..bottom {
            let v = row as f32 + 0.5 - y;
            for col in left..right {
                let u = col as f32 + 0.5 - x;
                let t = ((dx * u + dy * v) / span.max(0.001)).clamp(0., 1.);
                let dist = ((u - t * dx).powi(2) + (v - t * dy).powi(2)).sqrt();
                let coverage = (half - dist).clamp(0., 1.);
                let p = &mut pixels[(row * stride + col) as usize];
                *p = blend(*p, color, (alpha as f32 * coverage).round() as u32);
            }
        }
    }

    pub unsafe fn icon(&self, dc: HDC, x: i32, y: i32, s: i32) {
        let span = self.w.max(self.h);
        let w = (self.w * s / span).max(1);
        let h = (self.h * s / span).max(1);
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };
        let _ = AlphaBlend(
            dc,
            x + (s - w) / 2,
            y + (s - h) / 2,
            w,
            h,
            self.dc,
            0,
            0,
            self.w,
            self.h,
            blend,
        );
    }
}
fn pass(source: &[u32], dest: &mut [u32], w: i32, h: i32, r: i32) {
    for y in 0..h {
        let p = |x: i32| source[(y * w + x.clamp(0, w - 1)) as usize];
        let mut c = [0i32; 3];
        let update = |c: &mut [i32; 3], s: u32, sign: i32| {
            for (j, component) in c.iter_mut().enumerate() {
                *component += ((s >> (j * 8)) & 255) as i32 * sign
            }
        };
        for i in -r..=r {
            update(&mut c, p(i), 1);
        }
        for x in 0..w {
            let mut v = 0;
            for (j, component) in c.iter().enumerate() {
                v |= (((component + r) / (2 * r + 1)) as u32) << (j * 8)
            }
            dest[(x * h + y) as usize] = v;
            update(&mut c, p(x - r), -1);
            update(&mut c, p(x + r + 1), 1);
        }
    }
}
fn blend(a: u32, b: u32, t: u32) -> u32 {
    let rb = ((a & 0xff00ff) * (256 - t) + (b & 0xff00ff) * t) >> 8;
    let g = ((a & 0xff00) * (256 - t) + (b & 0xff00) * t) >> 8;
    (rb & 0xff00ff) | (g & 0xff00)
}

pub type Mask = &'static [(i32, &'static [u8])];

pub(crate) fn stamp(
    buffer: &mut [u32],
    width: i32,
    mask: Mask,
    center: Point,
    size: i32,
    color: u32,
) {
    let x0 = center.x - size / 2;
    let y0 = center.y - size / 2;
    if width <= 0
        || size <= 0
        || x0 < 0
        || y0 < 0
        || x0 + size > width
        || (y0 + size) as usize > buffer.len() / width as usize
    {
        return;
    }
    let Some(&(n, alpha)) = mask.iter().min_by_key(|(n, _)| (size - *n).abs()) else {
        return;
    };
    let sample = |x: i32, y: i32| alpha[(y * n + x) as usize] as f32;
    let offset = |v: i32| {
        let source = ((v as f32 + 0.5) * n as f32 / size as f32 - 0.5).clamp(0., (n - 1) as f32);
        (
            source as i32,
            (source as i32 + 1).min(n - 1),
            source.fract(),
        )
    };
    for y in 0..size {
        let (y0, y1, fy) = offset(y);
        let top = center.y - size / 2 + y;
        let left = center.x - size / 2;
        for x in 0..size {
            let p = &mut buffer[(top * width + left + x) as usize];
            let (x0, x1, fx) = offset(x);
            let horizontal = |y| (1. - fx) * sample(x0, y) + fx * sample(x1, y);
            let coverage = (1. - fy) * horizontal(y0) + fy * horizontal(y1);
            *p = blend(*p, color, (coverage * (256. / 255.)).round() as u32);
        }
    }
}

pub struct Label {
    font: HFONT,
    color: u32,
    shadow: bool,
    offset: i32,
}

impl Drop for Label {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.font.into());
        }
    }
}

impl Label {
    pub unsafe fn new(family: &str, size: i32, color: u32, shadow: bool) -> Self {
        let font = CreateFontW(
            -size,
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
            ANTIALIASED_QUALITY,
            0,
            &HSTRING::from(family),
        );
        Self {
            font,
            color,
            shadow,
            offset: (size / 12).max(1),
        }
    }

    pub unsafe fn measure(&self, dc: HDC, s: &str) -> i32 {
        let old = SelectObject(dc, self.font.into());
        let mut m = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &s.encode_utf16().collect::<Vec<_>>(), &mut m);
        SelectObject(dc, old);
        m.cx
    }

    unsafe fn line(&self, dc: HDC, text: &mut [u16], r: R, color: u32) {
        let old = SelectObject(dc, self.font.into());
        let mode = SetBkMode(dc, TRANSPARENT);
        let old_color = SetTextColor(dc, COLORREF((color & 0xffffff).swap_bytes() >> 8));
        let mut rect = RECT {
            left: r.x,
            top: r.y,
            right: r.right(),
            bottom: r.bottom(),
        };
        DrawTextW(
            dc,
            text,
            &mut rect,
            DT_NOPREFIX | DT_SINGLELINE | DT_END_ELLIPSIS | DT_VCENTER | DT_CENTER,
        );
        SetTextColor(dc, old_color);
        SetBkMode(dc, BACKGROUND_MODE(mode as _));
        SelectObject(dc, old);
    }

    pub unsafe fn draw(&self, out: &mut Image, s: &str, r: R) {
        if r.w <= 0 || r.h <= 0 || s.is_empty() {
            return;
        }
        let mut chars = s.encode_utf16().collect::<Vec<_>>();
        if self.shadow {
            let offset = self.offset.clamp(1, 3);
            let w = r.w.min(self.measure(out.dc, s) + offset * 4);
            if let Ok(mut mask) = Image::new(w, r.h) {
                mask.pixels().fill(0);
                self.line(mask.dc, &mut chars, R::new(0, 0, w, r.h), 0xffffff);
                let _ = GdiFlush();
                let alpha = mask.pixels();
                let mut temp = vec![0; alpha.len()];
                blur_alpha(alpha, &mut temp, w, r.h, offset);
                blur_alpha(&temp, alpha, r.h, w, offset);
                let left = r.x + (r.w - w) / 2;
                let top = r.y + offset;
                let stride = out.w;
                let right = w.min(stride - left);
                let bottom = (r.h - offset).min(out.h - top);
                let pixels = out.pixels();
                for y in (-top).max(0)..bottom {
                    for x in (-left).max(0)..right {
                        let a = alpha[(y * w + x) as usize];
                        if a > 0 {
                            let p = &mut pixels[((top + y) * stride + left + x) as usize];
                            *p = blend(*p, 0, a * 4 / 5);
                        }
                    }
                }
            }
        }
        self.line(out.dc, &mut chars, r, self.color);
    }
}

fn blur_alpha(src: &[u32], dest: &mut [u32], w: i32, h: i32, radius: i32) {
    for y in 0..h {
        let sample = |x: i32| {
            if x >= 0 && x < w {
                src[(y * w + x) as usize] & 255
            } else {
                0
            }
        };
        let mut sum = (0..=radius).map(sample).sum::<u32>();
        for x in 0..w {
            dest[(x * h + y) as usize] = sum / (2 * radius + 1) as u32;
            sum = sum + sample(x + radius + 1) - sample(x - radius);
        }
    }
}
