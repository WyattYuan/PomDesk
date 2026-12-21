use crate::{
    catalog::Catalog,
    config::{self, Writer},
    geometry::*,
    host::{self, Dest, Inbox, Panel},
    image::Image,
    model::*,
    navigation::{Go, Navigation},
    pages::{self, Page, Slot},
    rules,
    settings::Settings,
    store::Store,
    system,
    ui::{self, Action},
    view::{self, Interaction, Scene},
    wallpaper,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc::Receiver,
    time::Instant,
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::GdiFlush,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

const T_RENDER: usize = 1;
const T_REBIND: usize = 2;
const T_REFRESH: usize = 3;
const T_DIRECTORY: usize = 4;
const T_DRAG: usize = 5;
const T_TRAY: usize = 6;
const T_FOLD: usize = 7;
const T_ANIMATE: usize = 8;
const T_OFFLINE: usize = 10;
const T_REMIND: usize = 11;
const T_RULES: usize = 12;
const T_DROP: usize = 13;
const T_FULLSCREEN: usize = 14;
const T_MIDNIGHT: usize = 15;
const T_FLASH: usize = 16;
mod activity;
mod agent;
mod commands;
mod flow;
mod gesture;
mod interaction;
mod quiet;
mod render;
mod session;
mod shell;

const T_TAB: usize = 9;
#[path = "list_input.rs"]
mod list_input;
#[path = "organizer.rs"]
mod organizer;
type Background = Receiver<(String, crate::assets::Bitmap)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Redraw {
    Assets,
    Full,
}

pub struct Desk {
    pages: HashMap<u64, Page>,
    categories: HashMap<(u64, usize), usize>,
    restore: HashMap<u64, PathBuf>,
    pending_edit: HashMap<u64, PathBuf>,
    input_epoch: u64,
    cut: Vec<PathBuf>,
    notes: crate::notes::Notes,
    agent: agent::State,
    files: flow::Transfers,
    notice: Option<String>,
    pictures: wallpaper::Pictures,
    fades: HashMap<u64, render::Fade>,
    folds: HashMap<u64, render::Fold>,
    reduced_motion: bool,
    above: Option<system::Above>,
    gesture: gesture::Gesture,
    quiet: Option<quiet::Hidden>,
    flash: Option<u64>,
    merge: Option<(u64, Instant)>,
    dwell: Option<(u64, usize, Instant)>,
    updates: session::Updates,

    hub: HWND,
    root: Option<HWND>,
    screens: Vec<Screen>,
    layout: Layout,
    settings: Settings,
    editor: Option<crate::settings_bridge::Session>,
    dir: PathBuf,
    navigation: Navigation,
    assist: crate::snap::Assist,
    unfolded: Option<u64>,
    sharp: HashMap<String, Image>,
    original: Option<Background>,
    hotkey: bool,
    undo: Vec<Undo>,
    writer: Writer,
    panels: HashMap<u64, Panel>,
    inbox: Rc<Inbox>,
    catalog: Catalog,
    walls: HashMap<String, Image>,
    background: Background,
    scroll: HashMap<u64, usize>,
    hover: Option<(u64, Hit)>,
    folder_pressed: bool,

    drag: Option<Drag>,
    drag_hint: Option<(Panel, String)>,
    wheel_delta: Option<(u64, bool, i32)>,
    real_drag: bool,
    first_click: Option<(u64, PathBuf)>,
    preview: Option<Dest>,
    redraw_pending: Option<Redraw>,
    editor_revision: u64,
    tray_ok: bool,
    exit: bool,
    lab: bool,
    isolated: bool,
    start: Instant,
    settled: bool,
}
#[derive(Clone)]
struct Undo {
    rules: Option<(crate::preferences::Rules, crate::preferences::Rules)>,
    layout: Layout,
    removed: Vec<(u64, crate::settings::Overrides)>,
    fonts: Vec<(u64, crate::preferences::FontOverrides)>,
}
#[derive(Clone)]
struct Drag {
    id: u64,
    origin: Point,
    pending_threshold: Option<Point>,
    kind: DragKind,
}
#[derive(Clone)]
enum DragKind {
    Move {
        original: Placement,
        offset: Point,
    },
    Resize {
        original: Placement,
        rect: R,
        screen: usize,
        edge: Edge,
    },
    Tab {
        index: usize,
        active: bool,
    },
    Item {
        paths: Vec<PathBuf>,
        origins: crate::transfer::Origins,
        right: bool,
    },
}
impl Desk {
    pub unsafe fn new(
        hub: HWND,
        store: Store,
        saved: Option<Layout>,
        lab: bool,
        start: Instant,
        screens: Vec<Screen>,
    ) -> Result<Self> {
        let background = wallpaper::prepare(screens.clone(), hub.0 as isize, host::WALL, true, lab);
        let dir = store.dir().to_owned();
        let mut settings = store.settings().clone();
        let notice = store.notice().map(str::to_owned);
        if !lab {
            settings.login_startup = system::startup_enabled();
        }
        let writer = Writer::new(store, hub);
        let fresh = saved.is_none();
        let mut layout =
            saved.unwrap_or_else(|| config::defaults(&screens[0], lab.then_some(dir.as_path())));
        let changed = crate::displays::activate(&mut layout, &screens);
        if fresh || changed {
            writer.save(&layout, &settings);
        }
        let catalog = Catalog::new(hub);
        let files = flow::Transfers::new(&dir, lab, hub);
        let mut app = Self {
            pages: Default::default(),
            categories: Default::default(),
            restore: Default::default(),
            pending_edit: Default::default(),
            input_epoch: 0,
            cut: Vec::new(),
            notes: Default::default(),
            agent: Default::default(),
            files,
            notice,
            pictures: Default::default(),
            fades: Default::default(),
            folds: Default::default(),
            reduced_motion: system::reduced_motion(),
            above: None,
            gesture: Default::default(),
            quiet: None,
            flash: None,
            merge: None,
            dwell: None,
            updates: Default::default(),
            dir,
            settings,
            editor: None,
            navigation: Navigation::default(),
            assist: Default::default(),
            unfolded: None,
            sharp: HashMap::new(),
            original: None,
            hotkey: false,
            hub,
            root: None,
            screens,
            layout,
            undo: vec![],
            writer,
            panels: HashMap::new(),
            inbox: Rc::default(),
            catalog,
            walls: HashMap::new(),
            background,
            scroll: HashMap::new(),
            hover: None,
            folder_pressed: false,

            drag: None,
            drag_hint: None,
            wheel_delta: None,
            real_drag: false,
            first_click: None,
            preview: None,
            redraw_pending: None,
            editor_revision: 1,
            tray_ok: false,
            exit: false,
            lab,
            isolated: lab && std::env::var_os("POMDESK_OFFSCREEN").is_some(),
            start,
            settled: false,
        };
        app.sync_catalog(true);
        if !crate::displays::identified(&app.screens) {
            app.timer(T_REFRESH, 1000);
        }
        app.refresh_schedule();
        app.prepare_wall();
        Ok(app)
    }
    unsafe fn timer(&self, n: usize, time: u32) {
        SetTimer(Some(self.hub), n, time, None);
    }
    unsafe fn stop(&self, n: usize) {
        let _ = KillTimer(Some(self.hub), n);
    }
    unsafe fn tray(&mut self) {
        if self.isolated {
            return;
        }
        self.tray_ok = ui::tray(self.hub, false).is_ok();
        if !self.tray_ok {
            self.timer(T_TRAY, 2500)
        } else {
            self.stop(T_TRAY)
        }
    }
    unsafe fn bind(&mut self) -> Result<()> {
        self.reconcile(if let Some(above) = &self.above {
            Some(above.root)
        } else if self.isolated {
            Some(self.hub)
        } else {
            host::desktop()
        })
    }
    unsafe fn reconcile(&mut self, next: Option<HWND>) -> Result<()> {
        if next != self.root || self.panels.values().any(|p| !p.live()) {
            self.cancel();
            self.panels.clear();
            self.pages.clear();
            self.quiet.take();
            if !self.lab && self.above.is_none() {
                if let Some(root) = next {
                    quiet::recover(root);
                }
            }
            self.root = next;
        }
        if self.root.is_none() {
            self.timer(T_REBIND, 1000);
            return Ok(());
        }
        self.stop(T_REBIND);
        self.paint(None)?;
        if !self.lab {
            crate::updates::acknowledge();
        }
        if self.lab {
            let _ = GdiFlush();
            println!(
                "READY hwnd={} groups={} screens={} tray={} first_us={} fence=gdi view=Direct2D renderer={:?}",
                self.hub.0 as usize,
                self.panels.len(),
                self.screens.len(),
                self.tray_ok,
                self.start.elapsed().as_micros(),
                self.settings.renderer
            );
            for (i, s) in self.screens.iter().enumerate() {
                println!(
                    "SCREEN index={i} left={} top={} w={} h={} dpi={}",
                    s.area.x, s.area.y, s.area.w, s.area.h, s.dpi
                );
            }
            for g in &self.layout.groups {
                if let Some(p) = self.panels.get(&g.id) {
                    println!(
                        "PANEL id={} hwnd={} left={} top={} w={} h={} dpi={}",
                        g.id, p.hwnd.0 as usize, p.rect.x, p.rect.y, p.rect.w, p.rect.h, p.dpi
                    );
                }
            }
        }
        Ok(())
    }
    pub(crate) fn set_renderer(&mut self, backend: crate::preferences::Renderer) {
        self.settings.renderer = backend;
    }
    unsafe fn request_render(&mut self) {
        self.queue_redraw(Redraw::Full);
    }
    unsafe fn queue_redraw(&mut self, update: Redraw) {
        if self.redraw_pending.is_none() {
            self.timer(T_RENDER, 16);
        }
        // A late icon must not downgrade queued wallpaper, layout or style work.
        if self.redraw_pending != Some(Redraw::Full) {
            self.redraw_pending = Some(update);
        }
    }
    unsafe fn loaded(&mut self) {
        let mut dirty = self.pictures.loaded();
        for (name, bitmap) in self.background.try_iter() {
            if let Ok(img) = Image::from_bitmap(bitmap) {
                self.walls.insert(name, img);
                dirty = true;
            }
        }
        if let Some(rx) = &self.original {
            for (name, bitmap) in rx.try_iter() {
                if let Ok(img) = Image::from_bitmap(bitmap) {
                    self.sharp.insert(name, img);
                    dirty = true;
                }
            }
        }
        if dirty {
            self.request_render()
        }
    }
    fn set_monitors(&mut self, screens: Vec<Screen>) {
        for panel in self.panels.values_mut() {
            panel.reposition()
        }
        self.screens = screens;
    }
    unsafe fn refresh_monitors(&mut self) -> Result<()> {
        self.cancel();
        self.reduced_motion = system::reduced_motion();
        if let Ok(screens) = host::screens() {
            if !crate::displays::identified(&screens) {
                self.timer(T_REFRESH, 1250);
                return Ok(());
            }
            if self.above.is_some() {
                self.toggle_above()?;
            }
            if crate::displays::activate(&mut self.layout, &screens) {
                self.undo.clear();
                self.writer.save(&self.layout, &self.settings);
            }
            self.set_monitors(screens);
            self.refresh_schedule();
            self.sync_catalog(true);
            self.original = None;
            self.sharp.clear();
            self.prepare_wall();
            self.background = wallpaper::prepare(
                self.screens.clone(),
                self.hub.0 as isize,
                host::WALL,
                true,
                self.lab,
            );
            self.walls
                .retain(|k, _| self.screens.iter().any(|s| s.name == *k));
        } else {
            self.timer(T_REFRESH, 1250);
            return Ok(());
        }
        self.bind()
    }
    unsafe fn changed(&mut self, old: Layout) -> Result<()> {
        if self.layout != old {
            self.settings.recent = self
                .layout
                .groups
                .iter()
                .flat_map(|g| &g.tabs)
                .any(|t| matches!(t.content, Content::Recent));
            if self.undo.len() == 12 {
                self.undo.remove(0);
            }
            let removed = self
                .settings
                .boxes
                .iter()
                .filter(|(id, _)| self.layout.group(**id).is_none())
                .map(|(&id, &settings)| (id, settings))
                .collect();
            let fonts = self
                .settings
                .custom_fonts
                .iter()
                .filter(|(id, _)| self.layout.group(**id).is_none())
                .map(|(&id, font)| (id, font.clone()))
                .collect();
            self.prune();
            self.navigation.retain(&self.layout);
            self.refresh_editor();
            self.undo.push(Undo {
                rules: None,
                layout: old,
                removed,
                fonts,
            });
            self.prepare_wall();
            self.writer.save(&self.layout, &self.settings);
            self.sync_catalog(false);
            self.scroll.retain(|id, _| self.layout.group(*id).is_some());

            self.hover = None;
        }
        self.paint(None)
    }
    fn path(&self, id: u64, index: usize) -> Option<PathBuf> {
        self.pages
            .get(&id)?
            .paths()
            .get(index)
            .filter(|p| !p.as_os_str().is_empty())
            .cloned()
    }
    fn slot(&self, id: u64, index: usize) -> Slot {
        self.pages
            .get(&id)
            .and_then(|p| p.slots.get(index))
            .copied()
            .unwrap_or(Slot {
                tab: index,
                category: None,
            })
    }
    unsafe fn prune(&mut self) {
        let exists = |id: &u64| self.layout.group(*id).is_some();
        self.settings.boxes.retain(|id, _| exists(id));
        self.settings.custom_fonts.retain(|id, _| exists(id));
        self.restore.retain(|id, _| exists(id));
        self.categories.retain(|(id, _), _| exists(id));
        self.fades.retain(|id, _| exists(id));
        self.folds.retain(|id, _| exists(id));
        self.layout.displays.retain(&self.layout.groups);
        self.refresh_schedule();
    }
    fn hit(&self, id: u64, p: Point) -> Hit {
        self.panels
            .get(&id)
            .map(|v| v.targets().hit(p))
            .unwrap_or_default()
    }
    fn id_for(&self, hwnd: HWND) -> Option<u64> {
        self.panels
            .iter()
            .find(|(_, v)| v.hwnd == hwnd || v.files().hwnd() == hwnd)
            .map(|(id, _)| *id)
    }
    unsafe fn add(&mut self, tab: Tab, at: Point) -> Option<u64> {
        let screen = &self.screens[nearest(&self.screens, at)];
        let dpi = screen.dpi;
        let r = R::new(
            at.x - scale(160, dpi),
            at.y - scale(14, dpi),
            scale(384, dpi),
            scale(244, dpi),
        );
        let place = screen.place(screen.frame(&screen.place(r), false));
        let id = self.layout.add_group(place, tab);
        if id == 0 {
            ui::message(self.hub, "无法创建盒子，请检查名称及盒子数量。");
            None
        } else {
            Some(id)
        }
    }
}
unsafe fn key(code: VIRTUAL_KEY) -> bool {
    GetAsyncKeyState(code.0 as i32) < 0
}
unsafe fn button_down(primary: bool) -> bool {
    let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
    let key = if primary != swapped {
        VK_LBUTTON
    } else {
        VK_RBUTTON
    };
    GetAsyncKeyState(key.0 as i32) < 0
}
impl Desk {
    unsafe fn on_timer(&mut self, n: usize) -> Result<()> {
        if n != T_DRAG {
            self.stop(n)
        }
        match n {
            T_RENDER => {
                let pending = self.redraw_pending.take();
                let update = self.catalog.collect();
                if update.availability_changed && self.editor.is_some() {
                    self.tell(crate::preferences::CommandToEditor::BoxInfo(
                        self.box_info(),
                    ));
                }
                if pending == Some(Redraw::Assets) && update.icons_only {
                    self.refresh_icons()?;
                } else {
                    self.paint(None)?;
                }
            }
            T_REBIND => self.bind()?,
            T_REFRESH => self.refresh_monitors()?,
            T_DIRECTORY => {
                if self.drag.is_some() {
                    self.timer(T_DIRECTORY, 180)
                } else {
                    let desktop = self.catalog.refresh_changed();
                    if desktop && self.settings.rules.realtime {
                        self.timer(T_RULES, 600);
                    }
                    self.request_render();
                }
            }
            T_TAB => self.dwell_tab()?,
            T_DROP => self.external_hover()?,
            T_ANIMATE => self.animate()?,
            T_OFFLINE => {
                self.catalog.retry();
            }
            T_REMIND | T_MIDNIGHT => {
                self.refresh_schedule();
                self.invalidate_pages();
                self.request_render();
            }
            T_RULES => self.watch_desktop(false),
            T_FULLSCREEN => {
                self.request_render();
            }
            T_FLASH => {
                self.flash = None;
                self.paint(None)?;
            }
            T_FOLD => {
                if self.drag.is_some() {
                    self.timer(T_FOLD, 220)
                } else {
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let id = self
                        .id_for(WindowFromPoint(p))
                        .filter(|&id| self.display_settings().style(id).auto_fold);
                    if self.unfolded != id {
                        if let Some(old) = self.unfolded {
                            self.fold_to(old, true);
                        }
                        if let Some(new) = id {
                            self.fold_to(new, false);
                        }
                        self.unfolded = id;
                        self.paint(None)?;
                    }
                }
            }
            T_TRAY => self.tray(),
            T_DRAG => {
                if self.drag.is_none() {
                    self.stop(T_DRAG);
                    return Ok(());
                }
                if self.drag.as_ref().is_some_and(|d| {
                    self.panels
                        .get(&d.id)
                        .is_none_or(|p| p.hwnd != GetCapture())
                }) || GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0
                    || button_down(
                        self.drag
                            .as_ref()
                            .is_some_and(|d| matches!(d.kind, DragKind::Item { right: true, .. })),
                    )
                {
                    self.cancel();
                    self.paint(None)?;
                } else if self.real_drag {
                    let p = host::cursor();
                    if !button_down(
                        !self
                            .drag
                            .as_ref()
                            .is_some_and(|d| matches!(d.kind, DragKind::Item { right: true, .. })),
                    ) {
                        if self
                            .drag
                            .as_ref()
                            .is_some_and(|d| matches!(d.kind, DragKind::Item { .. }))
                        {
                            self.cancel();
                            self.paint(None)?;
                        } else {
                            self.finish_drag(p, 0)?;
                        }
                    } else {
                        self.drag_move(p)?
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    unsafe fn event(&mut self, msg: &MSG) -> Result<bool> {
        match msg.message {
            WM_INPUT if !self.lab && self.settings.double_click_hide && self.above.is_none() => {
                self.desktop_input(msg)?;
                // Raw input still needs the normal DefWindowProc cleanup.
                return Ok(false);
            }
            host::AGENT => self.agent_dispatch(),
            host::QUIT | WM_CLOSE => self.request_exit(),
            host::TRAY => match msg.lParam.0 as u32 {
                WM_LBUTTONUP => self.edit_settings(None)?,
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    let pt = host::cursor();
                    let dpi = self
                        .screens
                        .get(nearest(&self.screens, pt))
                        .map_or(96, |s| s.dpi as u32);
                    if let Some(a) = ui::tray_menu(self.hub, pt, dpi, self.dark())? {
                        self.action(0, Hit::Blank, pt, a)?;
                    }
                }
                _ => {}
            },
            WM_HOTKEY if self.hotkey && msg.wParam.0 == system::HOTKEY => self.toggle_above()?,
            host::MENU if self.lab => self.edit_settings(None)?,
            host::DESKTOP_COMMAND => self.desktop_command(msg.wParam.0)?,
            host::JOB => self.job_done()?,
            host::SHELL_DONE => self.shell_done()?,
            host::UPGRADE => self.update_result()?,
            host::BACKUP_FAILED => self.report("配置已保存。备份目录不可写，请检查备份位置。"),
            WM_CLIPBOARDUPDATE => self.clipboard_changed()?,
            host::FILES => self.file_events()?,
            host::IMAGES => self.queue_redraw(Redraw::Assets),
            host::WALL => self.loaded(),
            host::SETTINGS => self.settings_event()?,
            host::BARRIER if self.lab => {
                // Hidden lab windows never get a normal compositor frame. Time the
                // actual file view on one reusable DIB, without PNG or IPC overhead.
                if self.isolated && matches!(msg.lParam.0, -1 | -2) {
                    let single = msg.lParam.0 == -2;
                    if single {
                        // A synchronous lab message can overtake the control's
                        // posted LVN_ENDSCROLL notification.
                        self.scroll_paint(msg.wParam.0 as u64)?;
                    }
                    let panel = self
                        .panels
                        .get(&(msg.wParam.0 as u64))
                        .ok_or(Error::from(E_INVALIDARG))?;
                    let dst = Image::new(panel.rect.w, panel.rect.h)?;
                    let files = panel.files();
                    let mut times = [0u128; 41];
                    let before = files.counters().0;
                    for t in &mut times[..if single { 1 } else { 41 }] {
                        let started = Instant::now();
                        files.print(dst.dc);
                        let _ = GdiFlush();
                        *t = started.elapsed().as_micros();
                    }
                    let (draws, errors) = files.counters();
                    if single {
                        let elapsed = times[0];
                        times.fill(elapsed);
                    } else {
                        times[1..].sort_unstable();
                    }
                    println!("PAINT panel={} first_us={} median_us={} p95_us={} draws={} errors={errors} backend={}",msg.wParam.0,times[0],times[20],times[38],draws-before,files.backend());
                } else if self.isolated && msg.lParam.0 > 0 {
                    if let Some(panel) = self.panels.get(&(msg.lParam.0 as u64)) {
                        let snapshot = panel.surface().as_mut().map(|s| s.copy());
                        if let Some(snapshot) = snapshot {
                            let mut img = Image::from_bitmap(snapshot)?;
                            panel.files().print(img.dc);
                            let bytes: Vec<u8> = img
                                .copy()
                                .bgra
                                .into_iter()
                                .flat_map(u32::to_le_bytes)
                                .collect();
                            let _ = std::fs::write(self.dir.join("panel.bgra"), bytes);
                        }
                    }
                }
                let _ = GdiFlush();
                let (draws, failures) = self
                    .panels
                    .values()
                    .map(|p| p.files().counters())
                    .fold((0, 0), |(a, b), (n, m)| (a + n, b + m));
                println!(
                    "SYNC seq={} boxes={} icons={} paths={} busy={} renderer={:?} view=Direct2D d2d_draws={draws} errors={failures}",
                    msg.wParam.0,
                    self.panels.len(),
                    self.catalog.icon_count(),
                    self.catalog
                        .lists
                        .values()
                        .map(|l| l.entries.len())
                        .sum::<usize>(),
                    !self.catalog.idle() || self.files.busy(),self.settings.renderer
                );
            }
            host::SAVE_FAILED if self.lab => eprintln!("SAVE_FAILED 无法保存布局"),
            host::SAVE_FAILED => ui::message(
                self.hub,
                "无法保存布局。请检查磁盘空间或目录权限，布局仍保留在内存中。",
            ),
            host::REFRESH => self.timer(T_REFRESH, 180),
            host::REBIND => {
                self.tray();
                self.bind()?
            }
            host::DIR_CHANGED => self.timer(T_DIRECTORY, 220),
            host::PREVIEW => self.external_hover()?,
            host::TRANSFER => {
                self.drag_hint = None;
                self.dwell = None;
                for incoming in self.inbox.drops.take() {
                    self.receive(incoming)?;
                }
                self.request_render();
            }
            host::ABORT => {
                self.cancel();
                self.paint(None)?
            }
            WM_TIMER => self.on_timer(msg.wParam.0)?,
            _ => return Ok(false),
        }
        Ok(true)
    }
    unsafe fn desktop_command(&mut self, id: usize) -> Result<()> {
        if let Some(action) = crate::desktop_menu::action(id) {
            self.action(0, Hit::Blank, host::cursor(), action)?;
        }
        Ok(())
    }
    unsafe fn start_desktop(&mut self, command: Option<usize>) -> Result<()> {
        if let Some(id) = command {
            // Invoking a Shell verb must not trigger an automatic startup collection.
            self.watch_desktop_baseline();
            self.desktop_command(id)?;
        } else {
            self.watch_desktop(true);
        }
        Ok(())
    }
    pub unsafe fn run(&mut self, command: Option<usize>) -> Result<()> {
        self.tray();
        self.restore_hotkey();
        if self.settings.double_click_hide {
            self.listen_desktop(true);
        }
        self.bind()?;
        if !self.lab {
            if let Err(e) =
                crate::desktop_menu::configure(crate::desktop_menu::Registration::Refresh)
            {
                self.report(&format!("无法更新桌面右键菜单。{e}"));
            }
        }
        self.start_desktop(command)?;
        match crate::agent_pipe::listen(self.hub.0 as isize, host::AGENT) {
            Ok(rx) => self.agent.incoming = Some(rx),
            Err(e) => eprintln!("CLI unavailable: {e}"),
        }
        if !self.lab {
            let _ = windows::Win32::System::DataExchange::AddClipboardFormatListener(self.hub);
            if let Some(message) = self.notice.take() {
                self.report(&message);
            }
        }

        let mut editor_trials = if self.isolated {
            std::env::var("POMDESK_TEST_EDITOR")
                .ok()
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or_default()
        } else {
            0
        };
        let mut msg = MSG::default();
        while !self.exit {
            if editor_trials > 0 && self.editor.is_none() {
                self.edit_settings(None)?;
                editor_trials -= 1;
            }
            if let Some(event) = host::deferred() {
                msg = event
            } else {
                let result = GetMessageW(&mut msg, None, 0, 0);
                if result.0 < 0 {
                    return Err(Error::from_thread());
                }
                if result.0 == 0 {
                    break;
                }
            }
            if msg.message == WM_KEYDOWN && msg.wParam.0 == VK_ESCAPE.0 as usize {
                if self.drag.is_some() || self.folder_pressed {
                    self.cancel();
                    self.paint(None)?;
                    continue;
                }
                if self.above.is_some() && !self.panels.values().any(|p| p.files().manipulating()) {
                    self.toggle_above()?;
                    continue;
                }
            }
            if msg.message == WM_KEYDOWN
                && msg.wParam.0 == VK_RETURN.0 as usize
                && self
                    .panels
                    .values()
                    .any(|p| p.files().commit_edit(msg.hwnd))
            {
                continue;
            }
            let handled = if msg.hwnd == self.hub {
                self.event(&msg)
            } else if let Some(id) = self.id_for(msg.hwnd) {
                self.input(id, &msg)
            } else {
                Ok(false)
            };
            if self.isolated && msg.message == host::SETTINGS && self.editor.is_none() {
                if let Some(g) = self.layout.groups.first() {
                    println!(
                        "RESTORED icon_size={}",
                        self.display_settings().style(g.id).icon_size
                    );
                }
                if editor_trials == 0 {
                    self.exit = true;
                }
            }
            match handled {
                Ok(true) => {}
                Ok(false) => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                Err(err)
                    if self.root != host::desktop() || self.panels.values().any(|v| !v.live()) =>
                {
                    eprintln!("host changed: {err}");
                    self.timer(T_REBIND, 250);
                }
                Err(err) => return Err(err),
            }
        }
        self.cancel();
        self.quiet.take();
        if !self.lab {
            let _ = windows::Win32::System::DataExchange::RemoveClipboardFormatListener(self.hub);
            crate::clipboard::flush();
        }
        self.files.finish();
        self.job_done()?;
        self.panels.clear();
        if let Err(error) = self.writer.finish() {
            let message = format!("本次布局保存失败。{error}");
            if self.lab {
                return Err(Error::new(E_FAIL, message));
            }
            ui::message(self.hub, &message)
        }
        Ok(())
    }
}
impl Drop for Desk {
    fn drop(&mut self) {
        unsafe {
            self.assist.clear();
            if self.hotkey {
                let _ = system::set_hotkey(self.hub, None);
            }
            self.panels.clear();
            if !self.isolated {
                let _ = ui::tray(self.hub, true);
            }
        }
    }
}
#[cfg(test)]
#[path = "desktop_test.rs"]
mod desktop_test;
