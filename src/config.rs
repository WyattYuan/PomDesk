use crate::{
    geometry::{Screen, R},
    host,
    model::*,
    settings::Settings,
    store::Store,
};
use std::os::windows::ffi::OsStringExt;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{channel, Sender},
    thread::JoinHandle,
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        System::{Com::CoTaskMemFree, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

pub struct Profile {
    pub dir: PathBuf,
    pub title: HSTRING,
    pub lab: bool,
    pub command: Option<usize>,
    pub renderer: Option<crate::preferences::Renderer>,
    _lock: Owned<HANDLE>,
}
pub unsafe fn known(id: &GUID) -> Option<PathBuf> {
    let p = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
    let path = std::ffi::OsString::from_wide(p.as_wide());
    CoTaskMemFree(Some(p.0.cast()));
    Some(path.into())
}
pub fn default_storage(lab: Option<&Path>) -> Option<PathBuf> {
    let profile = match lab {
        Some(folder) => folder.to_owned(),
        None => unsafe { known(&FOLDERID_Profile) }?,
    };
    Some(profile.join("PomDeskFiles"))
}

impl Profile {
    pub unsafe fn acquire() -> Result<Option<Self>> {
        let mut args = std::env::args().skip(1);
        let mut key = String::from("default");
        let mut lab = false;
        let mut quit = false;
        let mut command = None;
        let mut renderer = None;
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--lab" => {
                    let name = args
                        .next()
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 40
                                && s.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                        })
                        .ok_or(Error::from(E_INVALIDARG))?;
                    key = format!("lab-{}", name.to_ascii_lowercase());
                    lab = true;
                }
                "--view" => {
                    if args.next().as_deref() != Some("d2d") {
                        return Err(Error::new(E_INVALIDARG, "文件区使用 Direct2D。"));
                    }
                }
                "--renderer" => {
                    use crate::preferences::Renderer;
                    renderer = Some(match args.next().as_deref() {
                        Some("hardware") => Renderer::Hardware,
                        Some("software") => Renderer::Software,
                        Some("auto") => Renderer::Auto,
                        _ => {
                            return Err(Error::new(
                                E_INVALIDARG,
                                "--renderer 支持 auto、hardware 或 software。",
                            ))
                        }
                    });
                }
                "--quit" => quit = true,
                flag => {
                    let id = crate::desktop_menu::command(flag)
                        .ok_or_else(|| Error::new(E_INVALIDARG, "未知的 PomDesk 命令。"))?;
                    if command.replace(id).is_some() {
                        return Err(Error::new(E_INVALIDARG, "每次只能执行一个桌面命令。"));
                    }
                }
            }
        }
        if quit && command.is_some() {
            return Err(Error::new(E_INVALIDARG, "不能同时退出和执行桌面命令。"));
        }
        let title = HSTRING::from(format!("PomDesk · {key}"));
        let mutex = HSTRING::from(format!(r"Local\PomDesk.1.{key}"));
        let handle = CreateMutexW(None, false, &mutex)?;
        let existing = GetLastError() == ERROR_ALREADY_EXISTS;
        let lock = Owned::new(handle);
        if quit {
            if let Ok(h) = FindWindowW(host::CONTROL, &title) {
                PostMessageW(Some(h), host::QUIT, WPARAM(0), LPARAM(0))?;
            }
        }
        if existing {
            if let Some(id) = command {
                crate::desktop_menu::forward(&title, id)?;
            }
        }
        if existing || quit {
            return Ok(None);
        }
        let dir = if lab {
            std::env::current_exe()
                .map_err(|_| Error::from(E_FAIL))?
                .parent()
                .ok_or(Error::from(E_FAIL))?
                .join("lab")
                .join(&key[4..])
        } else {
            known(&FOLDERID_LocalAppData)
                .ok_or(Error::from(E_FAIL))?
                .join("PomDesk")
                .join("v0.2")
        };
        Ok(Some(Self {
            dir,
            title,
            lab,
            command,
            renderer: renderer.filter(|_| lab),
            _lock: lock,
        }))
    }
}
pub fn links(title: &str) -> Tab {
    Tab::new(title.to_owned(), Content::Links(vec![]))
}
pub fn folder(path: PathBuf) -> Tab {
    let title = path
        .file_name()
        .unwrap_or_else(|| path.as_os_str())
        .to_string_lossy()
        .trim()
        .chars()
        .take(128)
        .collect::<String>();
    Tab::new(
        if title.is_empty() {
            "目录".into()
        } else {
            title
        },
        Content::Folder(path),
    )
}
pub unsafe fn defaults(screen: &Screen, lab: Option<&Path>) -> Layout {
    let mut layout = Layout::new(Vec::new());
    let a = screen.area;
    let r = |x1, y1, x2, y2| {
        let (x, y) = (a.x + a.w * x1 / 3072, a.y + a.h * y1 / 1824);
        let (end, bottom) = (a.x + a.w * x2 / 3072, a.y + a.h * y2 / 1824);
        let mut p = screen.place(R::new(x, y, end - x, bottom - y));
        p.h = p.h.max(156);
        p
    };
    let Some(dir) = lab else {
        let tab = known(&FOLDERID_Documents)
            .map(folder)
            .unwrap_or_else(|| links("收纳"));
        layout.add_group(r(1860, 40, 3020, 900), tab);
        return layout;
    };
    let home = dir.join("samples");
    let active = folder(home.join("Active"));
    layout.add_group(r(396, 16, 1513, 903), active);
    let id = layout.add_group(r(1513, 16, 3060, 903), links("其它"));
    for title in ["压缩", "图片", "快捷方式", "文档", "目录"] {
        layout.add_tab(id, links(title));
    }
    layout.group_mut(id).unwrap().active = 3;
    layout.add_group(r(1200, 903, 2076, 1543), folder(home.clone()));
    let mut gallery = folder(home.join("Pictures"));
    gallery.title = "图片".into();
    layout.add_group(r(2076, 903, 3060, 1543), gallery);
    layout
}

struct Snapshot {
    layout: Layout,
    settings: Settings,
    response: Option<Sender<std::io::Result<()>>>,
}

pub struct Writer {
    tx: Option<Sender<Snapshot>>,
    join: Option<JoinHandle<std::io::Result<()>>>,
}
impl Writer {
    pub fn new(mut store: Store, hub: HWND) -> Self {
        let (tx, rx) = channel::<Snapshot>();
        let handle = hub.0 as isize;
        let join = std::thread::spawn(move || {
            // A commit returns its error directly to the caller. Only unresolved
            // background writes should be reported again at shutdown.
            let mut background = Ok(());
            while let Ok(snapshot) = rx.recv() {
                let mut result = store.save_pair(&snapshot.layout, &snapshot.settings);
                if store.take_backup_error().is_some() {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(handle as _)),
                            host::BACKUP_FAILED,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                if let Some(tx) = snapshot.response {
                    if result.is_ok() {
                        background = Ok(());
                    }
                    match tx.send(result) {
                        Ok(()) => continue,
                        Err(undelivered) => result = undelivered.0,
                    }
                }
                background = result;
                if background.is_err() {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(handle as _)),
                            host::SAVE_FAILED,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
            background
        });
        Self {
            tx: Some(tx),
            join: Some(join),
        }
    }
    fn send(
        &self,
        layout: &Layout,
        settings: &Settings,
        response: Option<Sender<std::io::Result<()>>>,
    ) -> std::io::Result<()> {
        let err = || std::io::Error::other("配置写入线程已停止");
        self.tx
            .as_ref()
            .ok_or_else(err)?
            .send(Snapshot {
                layout: layout.clone(),
                settings: settings.clone(),
                response,
            })
            .map_err(|_| err())
    }
    pub fn save(&self, layout: &Layout, settings: &Settings) {
        if self.send(layout, settings, None).is_err() {
            unsafe { host::signal(host::SAVE_FAILED) }
        }
    }
    pub fn commit(&self, layout: &Layout, settings: &Settings) -> std::io::Result<()> {
        let (tx, rx) = channel();
        self.send(layout, settings, Some(tx))?;
        rx.recv()
            .map_err(|_| std::io::Error::other("配置写入线程已停止"))?
    }
    pub fn finish(&mut self) -> std::io::Result<()> {
        self.tx.take();
        match self.join.take() {
            Some(worker) => worker
                .join()
                .map_err(|_| std::io::Error::other("writer failed"))?,
            None => Ok(()),
        }
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}
