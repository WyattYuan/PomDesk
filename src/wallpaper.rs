use crate::{
    assets::Bitmap,
    geometry::{Screen, R},
    image::Image,
};
use std::{
    collections::HashMap,
    ptr::null_mut,
    sync::mpsc::{channel, sync_channel, Receiver, Sender},
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Gdi::*, GdiPlus as gp},
        System::Com::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

struct Decoder(usize);
impl Decoder {
    unsafe fn start() -> Option<Self> {
        let mut token = 0;
        let input = gp::GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        (gp::GdiplusStartup(&mut token, &input, null_mut()) == gp::Ok).then(|| Self(token))
    }
}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { gp::GdiplusShutdown(self.0) }
    }
}

struct Source {
    image: *mut gp::GpImage,
    w: i32,
    h: i32,
}
impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            gp::GdipDisposeImage(self.image);
        }
    }
}
impl Source {
    unsafe fn open(path: &str) -> Option<Self> {
        let mut image = null_mut();
        if gp::GdipLoadImageFromFile(&HSTRING::from(path), &mut image) != gp::Ok {
            return None;
        }
        let mut source = Self { image, w: 0, h: 0 };
        let (mut w, mut h) = (0, 0);
        gp::GdipGetImageWidth(image, &mut w);
        gp::GdipGetImageHeight(image, &mut h);
        if w == 0
            || h == 0
            || w > 65535
            || h > 65535
            || u64::from(w) * u64::from(h) > 128 * 1024 * 1024
        {
            return None;
        }
        source.w = w as i32;
        source.h = h as i32;
        Some(source)
    }

    unsafe fn draw(&self, out: &Image, r: R, tiled: bool) -> bool {
        let mut g = null_mut();
        if gp::GdipCreateFromHDC(out.dc, &mut g) != gp::Ok {
            return false;
        }
        gp::GdipSetInterpolationMode(g, gp::InterpolationModeHighQualityBicubic);
        gp::GdipSetPixelOffsetMode(g, gp::PixelOffsetModeHalf);
        let result = if tiled {
            let mut brush = null_mut();
            let status = gp::GdipCreateTexture(self.image, gp::WrapModeTile, &mut brush);
            if status == gp::Ok {
                gp::GdipScaleTextureTransform(
                    brush,
                    r.w as f32 / self.w as f32,
                    r.h as f32 / self.h as f32,
                    gp::MatrixOrderAppend,
                );
                gp::GdipTranslateTextureTransform(
                    brush,
                    r.x as f32,
                    r.y as f32,
                    gp::MatrixOrderAppend,
                );
                let painted = gp::GdipFillRectangleI(g, brush.cast(), 0, 0, out.w, out.h);
                gp::GdipDeleteBrush(brush.cast());
                painted
            } else {
                status
            }
        } else {
            gp::GdipDrawImageRectI(g, self.image, r.x, r.y, r.w, r.h)
        };
        gp::GdipDeleteGraphics(g);
        result == gp::Ok
    }

    unsafe fn picture(&self) -> Option<Bitmap> {
        let ratio = (1_048_576.0 / (self.w as f64 * self.h as f64))
            .sqrt()
            .min(1.);
        let w = (self.w as f64 * ratio).round().max(1.) as i32;
        let h = (self.h as f64 * ratio).round().max(1.) as i32;
        let mut out = Image::new(w, h).ok()?;
        out.pixels().fill(0);
        self.draw(&out, R::new(0, 0, w, h), false)
            .then(|| out.copy())
    }
}

struct Picture {
    visible: bool,
    image: Option<Image>,
}
struct Queue {
    request: Sender<String>,
    decoded: Receiver<(String, Option<Bitmap>)>,
}
impl Queue {
    fn start(hub: HWND, message: u32) -> Self {
        let (request, jobs) = channel::<String>();
        let (send, decoded) = sync_channel(1);
        let hwnd = hub.0 as isize;
        std::thread::spawn(move || unsafe {
            let Some(_decoder) = Decoder::start() else {
                return;
            };
            for path in jobs {
                let bitmap = Source::open(&path).and_then(|s| s.picture());
                if send.send((path, bitmap)).is_err() {
                    break;
                }
                if hwnd != 0 {
                    let _ = PostMessageW(Some(HWND(hwnd as _)), message, WPARAM(0), LPARAM(0));
                }
            }
        });
        Self { request, decoded }
    }
}

#[derive(Default)]
pub struct Pictures {
    cache: HashMap<String, Picture>,
    queue: Option<Queue>,
}

impl Pictures {
    pub fn get(&mut self, path: &str, hub: HWND, message: u32) -> Option<&Image> {
        if path.is_empty() {
            return None;
        }
        if !self.cache.contains_key(path) {
            let q = self.queue.get_or_insert_with(|| Queue::start(hub, message));
            q.request.send(path.to_owned()).ok()?;
            self.cache.insert(
                path.to_owned(),
                Picture {
                    visible: true,
                    image: None,
                },
            );
        }
        let pic = self.cache.get_mut(path)?;
        pic.visible = true;
        pic.image.as_ref()
    }

    pub fn loaded(&mut self) -> bool {
        let Some(queue) = &self.queue else {
            return false;
        };
        let mut changed = false;
        for (key, bitmap) in queue.decoded.try_iter() {
            if let (Some(pic), Some(result)) = (self.cache.get_mut(&key), bitmap) {
                pic.image = unsafe { Image::from_bitmap(result).ok() };
                changed |= pic.image.is_some();
            }
        }
        changed
    }

    pub fn trim(&mut self) {
        self.cache.retain(|_, pic| std::mem::take(&mut pic.visible));
        if self.cache.is_empty() {
            self.queue = None;
        }
    }
}
pub fn prepare(
    screens: Vec<Screen>,
    notify: isize,
    message: u32,
    blur: bool,
    lab: bool,
) -> Receiver<(String, Bitmap)> {
    let (tx, rx) = channel();
    if lab && std::env::var_os("POMDESK_TEST_EDITOR").is_some() {
        return rx;
    }
    std::thread::spawn(move || unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return;
        }
        if let Some(_decoder) = Decoder::start() {
            let desktop: Option<IDesktopWallpaper> =
                CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL).ok();
            let bounds = virtual_bounds(&screens);
            for screen in screens {
                if let Ok(image) = load(&screen, desktop.as_ref(), blur, bounds) {
                    if tx.send((screen.name, image)).is_err() {
                        break;
                    }
                    let _ = PostMessageW(Some(HWND(notify as _)), message, WPARAM(0), LPARAM(0));
                }
            }
            drop(desktop);
        }
        CoUninitialize();
    });
    rx
}

pub(crate) unsafe fn find_wallpaper(
    screen: &Screen,
    desktop: &IDesktopWallpaper,
) -> Option<String> {
    for i in 0..desktop.GetMonitorDevicePathCount().ok()? {
        let id = desktop.GetMonitorDevicePathAt(i).ok()?;
        let rect = desktop.GetMonitorRECT(id);
        let path = if rect.is_ok_and(|r| r.left == screen.full.x && r.top == screen.full.y) {
            desktop.GetWallpaper(id).ok()
        } else {
            None
        };
        CoTaskMemFree(Some(id.0.cast()));
        if let Some(p) = path {
            let name = p.to_string().ok();
            CoTaskMemFree(Some(p.0.cast()));
            return name;
        }
    }
    None
}
fn virtual_bounds(screens: &[Screen]) -> R {
    let x = screens.iter().map(|s| s.full.x).min().unwrap_or(0);
    let y = screens.iter().map(|s| s.full.y).min().unwrap_or(0);
    let right = screens.iter().map(|s| s.full.right()).max().unwrap_or(0);
    let bottom = screens.iter().map(|s| s.full.bottom()).max().unwrap_or(0);
    R::new(x, y, right - x, bottom - y)
}

// A live wallpaper is normally a foreign child of Explorer's WorkerW. Look for a
// visible monitor-sized window on the wallpaper layer, never capture its pixels.
unsafe fn live_window(screen: &Screen) -> bool {
    let owner = |window| {
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        process
    };
    let explorer = owner(GetShellWindow());
    if explorer == 0 {
        return false;
    }
    let area = screen.area;
    let covers = |root: HWND| {
        let mut previous = None;
        while let Ok(child) = FindWindowExW(Some(root), previous, None, None) {
            previous = Some(child);
            let process = owner(child);
            if process == 0
                || process == explorer
                || process == std::process::id()
                || !IsWindowVisible(child).as_bool()
            {
                continue;
            }
            let mut rect = RECT::default();
            if GetWindowRect(child, &mut rect).is_ok()
                && rect.left <= area.x
                && rect.top <= area.y
                && rect.right >= area.right()
                && rect.bottom >= area.bottom()
            {
                return true;
            }
        }
        false
    };
    for class in [w!("Progman"), w!("WorkerW")] {
        let mut previous = None;
        while let Ok(root) = FindWindowExW(None, previous, class, None) {
            previous = Some(root);
            if owner(root) != explorer {
                continue;
            }
            if covers(root)
                || FindWindowExW(Some(root), None, w!("WorkerW"), None).is_ok_and(covers)
            {
                return true;
            }
        }
    }
    false
}

pub fn live(image: &Image) -> bool {
    image.w == 1 && image.h == 1
}

fn destination(
    w: i32,
    h: i32,
    position: DESKTOP_WALLPAPER_POSITION,
    full: R,
    area: R,
    k: i32,
) -> R {
    let x = full.w as f64 / w as f64;
    let y = full.h as f64 / h as f64;
    let factor = match position {
        DWPOS_CENTER | DWPOS_TILE => 1.0,
        DWPOS_FIT => x.min(y),
        _ => x.max(y),
    };
    let (sw, sh) = if position == DWPOS_STRETCH {
        (full.w, full.h)
    } else {
        (
            (w as f64 * factor).round() as i32,
            (h as f64 * factor).round() as i32,
        )
    };
    let (x, y) = if position == DWPOS_TILE {
        (-area.x, -area.y)
    } else {
        (
            (full.w - sw) / 2 + full.x - area.x,
            (full.h - sh) / 2 + full.y - area.y,
        )
    };
    R::new(
        x / k,
        y / k,
        ((sw + k / 2) / k).max(1),
        ((sh + k / 2) / k).max(1),
    )
}

unsafe fn load(
    screen: &Screen,
    desktop: Option<&IDesktopWallpaper>,
    blur: bool,
    bounds: R,
) -> Result<Bitmap> {
    if live_window(screen) {
        return Ok(Bitmap {
            width: 1,
            height: 1,
            bgra: vec![0x16181c],
        });
    }
    let area = screen.area;
    let k = if blur { 4 } else { 1 };
    let w = (area.w + k - 1) / k;
    let h = (area.h + k - 1) / k;
    let mut im = Image::new(w, h)?;
    let path = desktop
        .and_then(|desk| find_wallpaper(screen, desk))
        .unwrap_or_else(|| {
            let mut buf = [0u16; 1024];
            let _ = SystemParametersInfoW(
                SPI_GETDESKWALLPAPER,
                buf.len() as u32,
                Some(buf.as_mut_ptr().cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
            String::from_utf16_lossy(&buf[..buf.iter().position(|&n| n == 0).unwrap_or(0)])
        });
    let bg = desktop
        .and_then(|d| d.GetBackgroundColor().ok())
        .unwrap_or_else(|| COLORREF(GetSysColor(COLOR_DESKTOP)));
    im.pixels().fill((bg.0 & 0xffffff).swap_bytes() >> 8);
    if !path.is_empty() {
        let position = desktop
            .and_then(|d| d.GetPosition().ok())
            .unwrap_or(DWPOS_FILL);
        let full = if position == DWPOS_SPAN {
            bounds
        } else {
            screen.full
        };
        // Slideshow and Spotlight sometimes announce a path before decoding it is possible.
        let mut image = Source::open(&path);
        if image.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(250));
            image = Source::open(&path);
        }
        if let Some(image) = image {
            let r = destination(image.w, image.h, position, full, area, k);
            if image.draw(&im, r, position == DWPOS_TILE) && blur {
                im.frost(screen.dpi);
            }
        }
    }
    Ok(im.copy())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wallpaper_uses_full_desktop_then_crops_to_work_area() {
        let left = R::new(-1920, 100, 1920, 1080);
        let area = R::new(-1920, 140, 1920, 1040);
        assert_eq!(
            destination(1920, 1080, DWPOS_FILL, left, area, 1),
            R::new(0, -40, 1920, 1080)
        );
        assert_eq!(
            destination(100, 100, DWPOS_FIT, left, area, 1),
            R::new(420, -40, 1080, 1080)
        );
        assert_eq!(
            destination(100, 100, DWPOS_FILL, left, area, 4),
            R::new(0, -115, 480, 480)
        );
        let full = R::new(-1920, 0, 4992, 1920);
        assert_eq!(
            destination(4992, 1920, DWPOS_SPAN, full, area, 1),
            R::new(0, -140, 4992, 1920)
        );
    }
}
