#![windows_subsystem = "windows"]
mod agent_api;
mod agent_pipe;
mod app;
mod assets;
mod canvas;
mod catalog;
mod cli_path;
mod clipboard;
mod config;
mod desktop_menu;
mod displays;
mod file_menu;
mod geometry;
mod glass;
mod history;
mod host;
mod image;
mod model;
mod native;
mod navigation;
mod notes;
mod ole;
mod pages;
mod preferences;
mod preview;
mod recent;
mod rules;
mod settings;
mod settings_bridge;
mod snap;
mod store;
mod surface;
mod system;
mod transfer;
mod ui;
mod update_files;
mod update_protocol;
mod updates;
mod version;
mod view;
mod wallpaper;
use std::time::Instant;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        System::Ole::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};

unsafe fn start(t: Instant) -> Result<()> {
    let Some(profile) = config::Profile::acquire()? else {
        return Ok(());
    };
    let (mut store, mut saved) = match store::Store::open(profile.dir.clone()) {
        Ok(pair) => pair,
        Err(e) if !profile.lab => {
            if !ui::confirm(
                HWND::default(),
                &format!("无法读取 PomDesk 配置。{e}\n是否从备份文件恢复？原配置会保留。"),
            ) {
                return Ok(());
            }
            let Some(file) = ui::pick(HWND::default(), false)?.into_iter().next() else {
                return Ok(());
            };
            history::recover(&profile.dir, &file)
                .and_then(|_| store::Store::open(profile.dir.clone()))
                .map_err(|e| Error::new(E_FAIL, format!("无法恢复配置。{e}")))?
        }
        Err(e) => return Err(Error::new(E_FAIL, e.to_string())),
    };
    if !profile.lab && saved.is_none() {
        let previous = profile.dir.parent().unwrap().join("layout.json");
        if previous.is_file() {
            let (_, layout) = store::read_snapshot(&previous)
                .map_err(|e| Error::new(E_FAIL, format!("无法导入原布局。{e}")))?;
            store
                .save_pair(&layout, &store.settings().clone())
                .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
            saved = Some(layout);
        }
    }
    let hub = host::create_hub(&profile.title)?;
    let run = launch(hub, store, saved, &profile, t);
    host::destroy_hub(hub);
    run
}

unsafe fn launch(
    hub: HWND,
    store: store::Store,
    saved: Option<model::Layout>,
    profile: &config::Profile,
    t: Instant,
) -> Result<()> {
    // During sign-in or a remote display handover Windows can briefly
    // enumerate no monitors. Do not project or persist a fictitious layout.
    let screens = loop {
        match host::screens() {
            Ok(screens) => break screens,
            Err(error) if profile.lab => return Err(error),
            Err(_) => {
                let mut message = MSG::default();
                if PeekMessageW(&mut message, Some(hub), host::QUIT, host::QUIT, PM_REMOVE)
                    .as_bool()
                    || host::deferred().is_some_and(|m| m.message == host::QUIT)
                {
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
    };
    let mut app = app::Desk::new(hub, store, saved, profile.lab, t, screens)?;
    if let Some(backend) = profile.renderer {
        app.set_renderer(backend);
    }
    app.run(profile.command)
}
fn main() {
    let t = Instant::now();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        use desktop_menu::Registration;
        let mut args = std::env::args().skip(1);
        let mode = match (args.next().as_deref(), args.next()) {
            (
                Some(
                    action @ ("--install-cli-path"
                    | "--uninstall-cli-path"
                    | "--enable-cli-path"
                    | "--disable-cli-path"),
                ),
                None,
            ) => {
                if let Err(e) = cli_path::setup(action) {
                    eprintln!("PomDesk: {e:#}");
                    std::process::exit(1);
                }
                return;
            }
            (Some("--register-desktop-menu"), None) => Some(Registration::Enable),
            (Some("--unregister-desktop-menu"), None) => Some(Registration::Disable),
            _ => None,
        };
        if let Some(mode) = mode {
            if let Err(e) = desktop_menu::configure(mode) {
                eprintln!("PomDesk: {e}");
                std::process::exit(1);
            }
            return;
        }
        let result = OleInitialize(None).and_then(|_| {
            let result = start(t);
            OleUninitialize();
            result
        });
        if let Err(e) = result {
            eprintln!("PomDesk: {e}");
            if !std::env::args().any(|arg| arg == "--lab") {
                MessageBoxW(
                    None,
                    &HSTRING::from(format!("PomDesk 无法继续运行。\n{e}")),
                    w!("PomDesk"),
                    MB_ICONERROR | MB_OK,
                );
            }
            std::process::exit(1)
        }
    }
}
