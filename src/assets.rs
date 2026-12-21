mod badges;

use std::{
    fs, io,
    mem::size_of,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        mpsc::{channel, sync_channel, Receiver, Sender},
        Arc, Weak,
    },
    thread,
};
use windows::{
    core::{Owned, HSTRING},
    Win32::{
        Foundation::{HWND, LPARAM, SIZE, WPARAM},
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, GdiFlush, GetDIBits, GetObjectW,
            SelectObject, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
        },
        System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        },
        UI::{
            Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW,
                StrCmpLogicalW, SHFILEINFOW, SHGFI_ICON, SHGFI_USEFILEATTRIBUTES, SIIGBF_ICONONLY,
                SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
            },
            WindowsAndMessaging::{DrawIconEx, PostMessageW, DI_NORMAL, HICON},
        },
    },
};

pub struct Bitmap {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u32>,
}

pub enum Ready {
    Listing {
        token: u64,
        path: PathBuf,
        directory: Option<crate::transfer::Identity>,
        result: io::Result<Vec<Record>>,
    },
    Icon {
        token: u64,
        path: PathBuf,
        pixels: i32,
        result: Option<Bitmap>,
    },
}

pub struct Assets {
    scans: Sender<(PathBuf, u64, bool, bool)>,
    icons: Sender<(PathBuf, i32, Weak<u64>)>,
    ready: Receiver<Ready>,
}

impl Assets {
    pub fn new(notify: isize, message: u32) -> Self {
        let (scans, folders) = channel::<(PathBuf, u64, bool, bool)>();
        let (icons, images) = channel::<(PathBuf, i32, Weak<u64>)>();
        let (results, ready) = sync_channel(16);
        let publish = move |item| {
            if results.send(item).is_err() {
                return false;
            }
            if notify != 0 {
                unsafe {
                    let _ = PostMessageW(Some(HWND(notify as _)), message, WPARAM(0), LPARAM(0));
                }
            }
            true
        };
        let folders = std::sync::Arc::new(std::sync::Mutex::new(folders));
        // A mapped drive may be unavailable while other roots are usable.
        for _ in 0..3 {
            let send_listing = publish.clone();
            let folders = folders.clone();
            thread::spawn(move || loop {
                let request = folders.lock().unwrap().recv();
                let Ok((path, token, recent, shortcuts)) = request else {
                    break;
                };
                // Bind drops to the folder that was displayed, even if a
                // removable drive is later replaced under the same letter.
                let directory = if recent {
                    None
                } else {
                    crate::transfer::Directory::lock(&path, false)
                        .ok()
                        .map(|d| d.id())
                };
                let result = if recent {
                    crate::recent::list(&path).map(|entries| {
                        entries
                            .into_iter()
                            .map(|(path, entry)| Record {
                                path,
                                entry: Some(entry),
                                ..Default::default()
                            })
                            .collect()
                    })
                } else {
                    list(&path, shortcuts)
                };
                if !send_listing(Ready::Listing {
                    token,
                    path,
                    directory,
                    result,
                }) {
                    break;
                }
            });
        }
        thread::spawn(move || unsafe {
            let com =
                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
            let dc = CreateCompatibleDC(None);
            let mut badges = badges::Cache::default();
            for (path, pixels, ticket) in images {
                // Only the UI keeps a request alive. Skip work that left every
                // viewport before the Shell thread got to it.
                let Some(token) = ticket.upgrade() else {
                    continue;
                };
                let result = if com && !dc.is_invalid() {
                    image(dc, &path, pixels, &mut badges)
                } else {
                    None
                };
                if !publish(Ready::Icon {
                    token: *token,
                    path,
                    pixels,
                    result,
                }) {
                    break;
                }
            }
            if !dc.is_invalid() {
                let _ = DeleteDC(dc);
            }
            if com {
                CoUninitialize();
            }
        });
        Self {
            scans,
            icons,
            ready,
        }
    }

    pub fn scan(&mut self, path: PathBuf, token: u64, recent: bool, shortcuts: bool) {
        let _ = self.scans.send((path, token, recent, shortcuts));
    }

    #[must_use = "dropping the ticket cancels queued icon work"]
    pub fn icon(&mut self, path: PathBuf, pixels: i32, token: u64) -> Arc<u64> {
        let ticket = Arc::new(token);
        let _ = self.icons.send((path, pixels, Arc::downgrade(&ticket)));
        ticket
    }

    pub fn drain(&mut self) -> Vec<Ready> {
        self.ready.try_iter().collect()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Record {
    pub path: PathBuf,
    pub folder: bool,
    pub shortcut_folder: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified: u64,
    pub created: u64,
    pub entry: Option<PathBuf>,
}

fn list(path: &Path, shortcuts: bool) -> io::Result<Vec<Record>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let Ok(meta) = entry.metadata() else { continue };
        let flags = meta.file_attributes();
        if flags & FILE_ATTRIBUTE_SYSTEM.0 != 0 {
            continue;
        }
        let folder = flags & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        let path = entry.path();
        let shortcut_folder = shortcuts
            && !folder
            && path
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("lnk"))
            && crate::recent::resolve(&path).is_some_and(|p| p.is_dir());
        entries.push((
            HSTRING::from(entry.file_name()),
            Record {
                path,
                folder,
                shortcut_folder,
                hidden: flags & FILE_ATTRIBUTE_HIDDEN.0 != 0,
                size: meta.file_size(),
                modified: meta.last_write_time(),
                created: meta.creation_time(),
                entry: None,
            },
        ));
    }
    entries.sort_unstable_by(|a, b| {
        b.1.folder
            .cmp(&a.1.folder)
            .then_with(|| unsafe { StrCmpLogicalW(&a.0, &b.0) }.cmp(&0))
            .then_with(|| a.1.path.cmp(&b.1.path))
    });
    Ok(entries.into_iter().map(|(_, e)| e).collect())
}

const MAX_SIDE: i32 = 512;

unsafe fn image(dc: HDC, path: &Path, pixels: i32, badges: &mut badges::Cache) -> Option<Bitmap> {
    if pixels <= 0 || path.as_os_str().is_empty() {
        return None;
    }
    let side = pixels.min(MAX_SIDE);
    let path = std::path::absolute(path).ok()?;
    let name = HSTRING::from(path.as_path());
    if name.contains(&0) {
        return None;
    }
    let shortcut = path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("lnk"));
    let factory = SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(&name, None).ok();
    let meta = factory.as_ref().and_then(|_| path.symlink_metadata().ok());
    let mut icon = None;
    if let Some(factory) = &factory {
        let special = (FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_REPARSE_POINT)
            .0;
        let modes: &[_] = match &meta {
            Some(m) if !shortcut && m.file_attributes() & special == 0 => {
                if m.is_dir() {
                    &[SIIGBF_RESIZETOFIT, SIIGBF_ICONONLY]
                } else {
                    &[SIIGBF_THUMBNAILONLY, SIIGBF_ICONONLY]
                }
            }
            _ => &[SIIGBF_ICONONLY],
        };
        for &flags in modes {
            if let Ok(handle) = factory.GetImage(SIZE { cx: side, cy: side }, flags) {
                let bitmap = Owned::new(handle);
                if let Some(mut image) = read_bitmap(dc, *bitmap, flags != SIIGBF_THUMBNAILONLY) {
                    if flags == SIIGBF_ICONONLY {
                        icon = Some(image);
                        break;
                    }
                    if flags == SIIGBF_THUMBNAILONLY {
                        badges.media(dc, &path, &mut image);
                    }
                    return Some(image);
                }
            }
        }
    }
    let mut image = icon.or_else(|| fallback(dc, &name, side, shortcut))?;
    if meta.is_some_and(|m| {
        m.is_file()
            && m.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_REPARSE_POINT).0 == 0
    }) && factory.is_some_and(|f| badges::requests_shield(&f, &path, shortcut))
    {
        badges.shield(dc, &mut image);
    }
    Some(image)
}

unsafe fn fallback(dc: HDC, name: &HSTRING, side: i32, shortcut: bool) -> Option<Bitmap> {
    // SHGFI_ICON adds an arrow to .lnk even without SHGFI_ADDOVERLAYS.
    if shortcut {
        return badges::shortcut_icon(dc, name, side);
    }
    for flags in [SHGFI_ICON, SHGFI_ICON | SHGFI_USEFILEATTRIBUTES] {
        let mut info = SHFILEINFOW::default();
        if SHGetFileInfoW(
            name,
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        ) != 0
        {
            let icon = Owned::new(info.hIcon);
            return render_icon(dc, *icon, side);
        }
    }
    None
}

fn top_down(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    }
}

unsafe fn read_bitmap(dc: HDC, bitmap: HBITMAP, straight_alpha: bool) -> Option<Bitmap> {
    let mut info = BITMAP::default();
    if GetObjectW(
        bitmap.into(),
        size_of::<BITMAP>() as i32,
        Some((&raw mut info).cast()),
    ) == 0
    {
        return None;
    }
    let (width, height) = (info.bmWidth, info.bmHeight);
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let mut bgra = vec![0u32; (width * height) as usize];
    if GetDIBits(
        dc,
        bitmap,
        0,
        height as u32,
        Some(bgra.as_mut_ptr().cast()),
        &mut top_down(width, height),
        DIB_RGB_COLORS,
    ) != height
    {
        return None;
    }
    if info.bmBitsPixel < 32 || (bgra.iter().all(|p| p >> 24 == 0) && bgra.iter().any(|&p| p != 0))
    {
        for p in &mut bgra {
            *p |= 0xff000000;
        }
    } else {
        // Shell icons and folder previews have straight alpha. PNG thumbnails are premultiplied,
        // but the Shell scaler can overshoot alpha along high-contrast edges.
        for p in &mut bgra {
            let [b, g, r, a] = p.to_le_bytes();
            if a != 255 {
                let channel = |c: u8| {
                    if straight_alpha {
                        ((c as u16 * a as u16 + 127) / 255) as u8
                    } else {
                        c.min(a)
                    }
                };
                *p = u32::from_le_bytes([channel(b), channel(g), channel(r), a]);
            }
        }
    }
    Some(Bitmap {
        width,
        height,
        bgra,
    })
}

unsafe fn render_icon(dc: HDC, icon: HICON, side: i32) -> Option<Bitmap> {
    let mut bits = std::ptr::null_mut();
    let dib = Owned::new(
        CreateDIBSection(
            None,
            &top_down(side, side * 2),
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
        .ok()?,
    );
    let old = SelectObject(dc, (*dib).into());
    if old.is_invalid() {
        return None;
    }
    let n = (side * side) as usize;
    let bits = bits.cast::<u32>();
    bits.write_bytes(0, n);
    bits.add(n).write_bytes(255, n);
    let a = DrawIconEx(dc, 0, 0, icon, side, side, 0, None, DI_NORMAL);
    let b = DrawIconEx(dc, 0, side, icon, side, side, 0, None, DI_NORMAL);
    let _ = GdiFlush();
    SelectObject(dc, old);
    a.ok()?;
    b.ok()?;
    let (dark, light) = std::slice::from_raw_parts(bits, n * 2).split_at(n);
    let bgra = recover_alpha_from_black_and_white(dark, light);
    Some(Bitmap {
        width: side,
        height: side,
        bgra,
    })
}

fn recover_alpha_from_black_and_white(dark: &[u32], light: &[u32]) -> Vec<u32> {
    dark.iter()
        .zip(light)
        .map(|(&d, &l)| {
            let [b, g, r, _] = d.to_le_bytes();
            let alpha = 255 - (l as u8).saturating_sub(b);
            u32::from_le_bytes([b, g, r, alpha.max(b).max(g).max(r)])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::windows::fs::OpenOptionsExt, time::Duration};

    #[test]
    fn visible_folders_first_in_logical_order() -> io::Result<()> {
        let sample = tempfile::tempdir()?;
        let root = sample.path();
        for name in ["目录10", "目录2"] {
            fs::create_dir(root.join(name))?;
        }
        for (name, flags) in [
            ("A10", FILE_ATTRIBUTE_NORMAL),
            ("A2", FILE_ATTRIBUTE_NORMAL),
            ("hidden", FILE_ATTRIBUTE_HIDDEN),
            ("system", FILE_ATTRIBUTE_SYSTEM),
        ] {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .attributes(flags.0)
                .open(root.join(name))?;
        }
        let result = list(root, false);
        assert_eq!(
            result?
                .into_iter()
                .filter(|r| !r.hidden)
                .map(|r| r.path)
                .collect::<Vec<_>>(),
            ["目录2", "目录10", "A2", "A10"].map(|s| root.join(s))
        );
        Ok(())
    }

    #[test]
    fn icon_worker_returns_a_premultiplied_system_icon() {
        let mut assets = Assets::new(0, 0);
        let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("explorer.exe");
        // The expired request must not consume a Shell call or emit a result.
        assets.icons.send((exe.clone(), 64, Weak::new())).unwrap();
        let _ticket = assets.icon(exe.clone(), 64, 42);
        let item = assets.ready.recv_timeout(Duration::from_secs(10)).unwrap();
        let Ready::Icon {
            token: 42,
            path,
            pixels: 64,
            result: Some(bitmap),
        } = item
        else {
            panic!("expected Explorer icon");
        };
        assert_eq!(path, exe);
        assert_eq!(bitmap.bgra.len(), (bitmap.width * bitmap.height) as usize);
        assert!(bitmap.bgra.iter().any(|&p| p != 0));
        assert!(bitmap.bgra.iter().all(|p| {
            let [b, g, r, a] = p.to_le_bytes();
            b.max(g).max(r) <= a
        }));
    }

    #[test]
    fn plain_shortcuts_preserve_the_shell_icon_and_elevation_decision() {
        use windows::{
            core::Interface,
            Win32::{
                System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER},
                UI::Shell::{IShellLinkW, ShellLink},
            },
        };
        let exe = std::env::current_exe().unwrap();
        let sample = tempfile::tempdir_in(exe.parent().unwrap()).unwrap();
        let root = sample.path();
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                .ok()
                .unwrap();
            let dc = CreateCompatibleDC(None);
            let mut cache = badges::Cache::default();
            for name in ["explorer.exe", "regedit.exe"] {
                let target = windows.join(name);
                let shortcut = root.join(format!("{name}.lnk"));
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                link.SetPath(&HSTRING::from(target.as_path())).unwrap();
                link.cast::<IPersistFile>()
                    .unwrap()
                    .Save(&HSTRING::from(shortcut.as_path()), true)
                    .unwrap();
                let source = image(dc, &target, 64, &mut cache).unwrap();
                let linked = image(dc, &shortcut, 64, &mut cache).unwrap();
                let factory = SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(
                    &HSTRING::from(target.as_path()),
                    None,
                )
                .unwrap();
                let raw = Owned::new(
                    factory
                        .GetImage(SIZE { cx: 64, cy: 64 }, SIIGBF_ICONONLY)
                        .unwrap(),
                );
                let mut expected = read_bitmap(dc, *raw, true).unwrap();
                if badges::requests_shield(&factory, &target, false) {
                    cache.shield(dc, &mut expected);
                }
                assert!(source.bgra == expected.bgra, "unexpected shield on {name}");
                assert!(
                    source.bgra == linked.bgra,
                    "unexpected link overlay on {name}"
                );
                let fallback =
                    |path: &Path| badges::shortcut_icon(dc, &HSTRING::from(path), 48).unwrap();
                assert!(fallback(&target).bgra == fallback(&shortcut).bgra);
            }
            let _ = DeleteDC(dc);
            CoUninitialize();
        }
        sample.close().unwrap();
    }
}
