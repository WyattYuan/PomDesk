//! The Shell returns the icon without Explorer's decorations. Ask the Shell
//! whether to show elevation and use only its stock or associated icons.
use super::{render_icon, Bitmap};
use std::{
    collections::HashMap,
    mem::size_of,
    path::{Component, Path, Prefix},
};
use windows::{
    core::{Interface, Owned, HSTRING},
    Win32::{
        Graphics::Gdi::HDC,
        Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_NORMAL},
        System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
        UI::{
            Controls::{IImageList, ILD_TRANSPARENT},
            Shell::{Common::*, *},
        },
    },
};

pub(super) unsafe fn requests_shield(
    factory: &IShellItemImageFactory,
    path: &Path,
    shortcut: bool,
) -> bool {
    if shortcut {
        // Read the raw target locally, never call IShellLink::Resolve or run it.
        if crate::recent::resolve(path).is_none() {
            return false;
        }
    } else {
        let Some(ext) = path.extension() else {
            return false;
        };
        if !["exe", "com", "msc", "cpl", "msi", "scr", "bat", "cmd"]
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(s))
        {
            return false;
        }
        if !matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return false;
        }
        let Some(root) = path.ancestors().last() else {
            return false;
        };
        if !matches!(
            GetDriveTypeW(&HSTRING::from(root)),
            DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK
        ) {
            return false;
        }
    }
    let Ok(item) = factory.cast::<IShellItem>() else {
        return false;
    };
    let Ok(extractor) = item.BindToHandler::<_, IExtractIconW>(None, &BHID_SFUIObject) else {
        return false;
    };
    let mut location = [0; 1024];
    let mut flags = 0;
    let mut index = 0;
    extractor
        .GetIconLocation(
            GIL_FORSHELL | GIL_CHECKSHIELD,
            &mut location,
            &mut index,
            &mut flags,
        )
        .is_ok()
        && flags & (GIL_SHIELD | GIL_FORCENOSHIELD) == GIL_SHIELD
}

pub(super) unsafe fn shortcut_icon(dc: HDC, name: &HSTRING, side: i32) -> Option<Bitmap> {
    let mut info = SHFILEINFOW::default();
    if SHGetFileInfoW(
        name,
        FILE_ATTRIBUTE_NORMAL,
        Some(&mut info),
        size_of::<SHFILEINFOW>() as u32,
        SHGFI_SYSICONINDEX,
    ) == 0
    {
        return None;
    }
    let list: IImageList = SHGetImageList(SHIL_EXTRALARGE as i32).ok()?;
    let icon = Owned::new(list.GetIcon(info.iIcon, ILD_TRANSPARENT.0).ok()?);
    render_icon(dc, *icon, side)
}

#[derive(Hash, PartialEq, Eq)]
enum Badge {
    Shield,
    Media(String),
}

impl Badge {
    unsafe fn load(&self, dc: HDC, side: i32) -> Option<Bitmap> {
        let icon = match self {
            Self::Shield => {
                let mut info = SHSTOCKICONINFO {
                    cbSize: size_of::<SHSTOCKICONINFO>() as u32,
                    ..Default::default()
                };
                let size = if side <= 16 {
                    SHGSI_SMALLICON
                } else {
                    SHGSI_LARGEICON
                };
                SHGetStockIconInfo(SIID_SHIELD, SHGSI_ICON | size, &mut info).ok()?;
                info.hIcon
            }
            Self::Media(ext) => {
                let mut kind = PERCEIVED::default();
                let mut flags = 0;
                AssocGetPerceivedType(&HSTRING::from(ext), &mut kind, &mut flags, None).ok()?;
                if !matches!(
                    kind,
                    PERCEIVED_TYPE_IMAGE | PERCEIVED_TYPE_VIDEO | PERCEIVED_TYPE_AUDIO
                ) {
                    return None;
                }
                // Ask for the type icon only. No second extraction from the media file.
                let mut info = SHFILEINFOW::default();
                let size = if side <= 16 {
                    SHGFI_SMALLICON
                } else {
                    SHGFI_LARGEICON
                };
                if SHGetFileInfoW(
                    &HSTRING::from(format!("item{ext}")),
                    FILE_ATTRIBUTE_NORMAL,
                    Some(&mut info),
                    size_of::<SHFILEINFOW>() as u32,
                    SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | size,
                ) == 0
                {
                    return None;
                }
                info.hIcon
            }
        };
        let icon = Owned::new(icon);
        render_icon(dc, *icon, side)
    }
}

// Private to the icon worker. Cache negative associations too, with a fixed
// bound on the number and dimensions of retained bitmaps.
#[derive(Default)]
pub(super) struct Cache(HashMap<(Badge, i32), Option<Bitmap>>);

impl Cache {
    pub(super) unsafe fn media(&mut self, dc: HDC, path: &Path, image: &mut Bitmap) {
        if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            self.apply(
                dc,
                Badge::Media(format!(".{}", ext.to_ascii_lowercase())),
                image,
            );
        }
    }

    pub(super) unsafe fn shield(&mut self, dc: HDC, image: &mut Bitmap) {
        self.apply(dc, Badge::Shield, image);
    }

    unsafe fn apply(&mut self, dc: HDC, badge: Badge, image: &mut Bitmap) {
        let side = ((image.width.max(image.height) + 1) / 3)
            .clamp(8, 48)
            .min(image.width.min(image.height) * 2 / 3);
        if side < 7 {
            return;
        }
        if self.0.len() >= 64 {
            self.0.clear();
        }
        let overlay = self
            .0
            .entry((badge, side))
            .or_insert_with_key(|(badge, side)| badge.load(dc, *side));
        if let Some(overlay) = overlay {
            composite(image, overlay);
        }
    }
}

fn composite(image: &mut Bitmap, overlay: &Bitmap) {
    let width = image.width as usize;
    let side = overlay.width as usize;
    let start = image.bgra.len() - width * side + width - side;
    // A provider can already include this badge. In premultiplied BGRA,
    // source-over leaves each channel in [source, source + 255 - alpha].
    // Avoid thickening translucent edges on such images.
    if image.bgra[start..]
        .chunks(width)
        .zip(overlay.bgra.chunks_exact(side))
        .all(|(dst, src)| {
            dst.iter().zip(src).all(|(&pixel, &mark)| {
                let inverse = 255 - (mark >> 24) as u8;
                pixel
                    .to_le_bytes()
                    .into_iter()
                    .zip(mark.to_le_bytes())
                    .all(|(p, m)| p >= m && p - m <= inverse)
            })
        })
    {
        return;
    }
    let rows = image.bgra[start..]
        .chunks_mut(width)
        .zip(overlay.bgra.chunks_exact(side));
    for (dst, src) in rows {
        for (pixel, &mark) in dst.iter_mut().zip(src) {
            let inverse = 255 - (mark >> 24);
            let mut out = mark.to_le_bytes();
            for (a, b) in out.iter_mut().zip(pixel.to_le_bytes()) {
                *a += ((b as u32 * inverse + 127) / 255) as u8;
            }
            *pixel = u32::from_le_bytes(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Graphics::Gdi::{CreateCompatibleDC, DeleteDC},
        System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        },
    };

    #[test]
    fn translucent_edges_are_composited_once_at_bottom_right() {
        let mut image = Bitmap {
            width: 4,
            height: 3,
            bgra: vec![0x80402010; 12],
        };
        let mark = Bitmap {
            width: 2,
            height: 2,
            bgra: vec![0, 0x80800000, 0xff00ff00, 0],
        };
        composite(&mut image, &mark);
        let mut expected = vec![0x80402010; 12];
        expected[7] = 0xc0a01008;
        expected[10] = 0xff00ff00;
        assert_eq!(image.bgra, expected);
        composite(&mut image, &mark);
        assert_eq!(image.bgra, expected);
    }

    #[test]
    fn only_recognized_media_thumbnails_get_a_type_icon() {
        unsafe {
            let flags = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
            CoInitializeEx(None, flags).ok().unwrap();
            let dc = CreateCompatibleDC(None);
            let mut badges = Cache::default();
            let mut image = Bitmap {
                width: 48,
                height: 32,
                bgra: vec![0; 48 * 32],
            };
            badges.media(dc, Path::new("test.txt"), &mut image);
            badges.media(dc, Path::new("test.lnk"), &mut image);
            assert!(image.bgra.iter().all(|p| *p == 0));
            badges.media(dc, Path::new("test.PNG"), &mut image);
            let _ = DeleteDC(dc);
            CoUninitialize();
            assert!(image.bgra.iter().any(|p| *p != 0));
            for (i, pixel) in image.bgra.iter().enumerate() {
                if *pixel != 0 {
                    assert!(i % 48 >= 32 && i / 48 >= 16);
                }
                let [b, g, r, a] = pixel.to_le_bytes();
                assert!(b.max(g).max(r) <= a);
            }
        }
    }
}
