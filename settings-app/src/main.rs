#![windows_subsystem = "windows"]

mod appearance;
mod autosave;
mod box_popup;
mod boxes;
mod desktop;
#[cfg(feature = "snapshots")]
mod lab;
mod layout;
mod organize;
#[path = "../../src/preferences.rs"]
mod preferences;
mod rebase;
mod search;
mod window_dpi;

use appearance::{Adjust, FontSlot, Menu, StylePage};
use desktop::{Collection, Dialog};
use gpui::{prelude::*, *};
use gpui_kit::component::{
    Disableable, Sizable, Theme, ThemeMode,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    slider::{Slider, SliderEvent, SliderState},
    switch::Switch,
};
use preferences::*;
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    General,
    Style,
    Interaction,
    Manage,
    Organize,
    Backups,
    Extensions,
    About,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Search,
    RuleName,
    Patterns,
    Extensions,
    Target,
    Sample,
    Exclude,
    Rename,
    Days,
    Color,
}

struct Editor {
    draft: Settings,
    baseline: rebase::Baseline,
    startup_legacy: bool,
    cli_path: CliPath,
    default_storage: Option<String>,
    default_backup: String,
    boxes: Vec<(u64, String)>,
    mappings: BTreeMap<u64, String>,
    box_info: BTreeMap<u64, BoxInfo>,
    box_popup: Option<box_popup::Popup>,
    targets: Vec<String>,
    page: Page,
    style_page: StylePage,
    search: search::Search,
    scrolls: [ScrollHandle; 16],
    scope: Option<u64>,
    sliders: Vec<Entity<SliderState>>,
    fields: Vec<Entity<InputState>>,
    selected: Option<organize::RuleEdit>,
    sorting: Option<organize::Reordering>,
    dark: bool,
    menu: Option<(Menu, Point<Pixels>)>,
    dialog: Option<Dialog>,
    backups: Option<Vec<BackupInfo>>,
    importing: bool,
    collection: Option<Collection>,
    recording: bool,
    message: String,
    failure: bool,
    saving: bool,
    show_undo: bool,
    autosave: autosave::AutoSave,
    hosted: bool,
    focus: FocusHandle,
}

fn emit(message: EditorEvent) {
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &message).is_err()
        || out.write_all(b"\n").and_then(|_| out.flush()).is_err()
    {
        std::process::exit(1);
    }
}

fn read_bounds(path: Option<&Path>, cx: &App) -> (WindowBounds, Option<DisplayId>) {
    if let Some([x, y, w, h]) = path
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<[f32; 4]>(&b).ok())
        && w >= 800.
        && h >= 560.
    {
        let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        if let Some(display) = cx.displays().iter().find(|d| {
            let screen = d.bounds();
            screen.contains(&bounds.origin)
                && screen.contains(&bounds.top_right())
                && bounds.size.height <= screen.size.height
        }) {
            return (WindowBounds::Windowed(bounds), Some(display.id()));
        }
    }
    let mut desired = size(px(1080.), px(722.));
    if let Some(display) = cx.primary_display() {
        let area = display.bounds().size;
        desired.width = desired.width.min((area.width - px(32.)).max(px(800.)));
        desired.height = desired.height.min((area.height - px(72.)).max(px(560.)));
    }
    (
        WindowBounds::Windowed(Bounds::centered(None, desired, cx)),
        None,
    )
}

fn apply_theme(choice: ThemeChoice, appearance: WindowAppearance, cx: &mut App) -> bool {
    let dark = match choice {
        ThemeChoice::Dark => true,
        ThemeChoice::Light => false,
        ThemeChoice::System => matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    };
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    Theme::update(cx, |t| {
        t.font_family = "Microsoft YaHei UI".into();
        t.colors.primary = rgb(if dark { 0x349aff } else { 0x0c8bfd }).into();
        t.colors.slider_bar = t.colors.primary;
        t.colors.switch = rgb(if dark { 0x282828 } else { 0xe4e5e6 }).into();
        t.colors.switch_thumb = rgb(0xffffff).into();
        t.radius = px(8.);
    });
    dark
}

impl Editor {
    fn new(
        open: Opening,
        hosted: bool,
        layout_file: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let editor = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            editor
                .update(cx, |editor, cx| editor.may_close(cx))
                .unwrap_or(true)
        });
        window.focus(&focus, cx);
        if let Some(path) = layout_file {
            let last = std::rc::Rc::new(std::cell::Cell::new(window_dpi::client_bounds(window)));
            let observed = last.clone();
            cx.observe_window_bounds(window, move |_, win, _| {
                if let Some(data) = window_dpi::client_bounds(win) {
                    observed.set(Some(data));
                }
            })
            .detach();
            let main_window = window.window_handle().window_id();
            cx.on_window_closed(move |_, id| {
                if id != main_window {
                    return;
                }
                if let Some(data) = last.get()
                    && let Ok(json) = serde_json::to_vec(&data)
                {
                    let _ = std::fs::write(&path, json);
                }
            })
            .detach();
        }
        let dark = apply_theme(open.settings.theme, window.appearance(), cx);
        cx.observe_window_appearance(window, |e, win, cx| {
            if e.draft.theme == ThemeChoice::System {
                e.dark = apply_theme(e.draft.theme, win.appearance(), cx);
                cx.notify();
            }
        })
        .detach();
        let fields = [
            "搜索设置",
            "规则名称",
            "* 或 报告*.pdf",
            "pdf;docx",
            "目标盒子",
            "输入文件名试匹配",
            "例如 *.tmp;草稿.*",
            "新名称",
            "1 到 3650",
            "例如 #FFFFFF",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, placeholder)| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            cx.subscribe(&input, move |e, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    if i == Field::Days as usize {
                        e.finish_field(Field::Days, cx);
                    } else if i == Field::Exclude as usize {
                        e.finish_field(Field::Exclude, cx);
                    }
                }
                if matches!(event, InputEvent::Change) {
                    if (Field::RuleName as usize..=Field::Target as usize).contains(&i) {
                        e.stash(cx);
                    }
                    cx.notify();
                }
            })
            .detach();
            input
        })
        .collect();
        let sliders = Adjust::ALL
            .iter()
            .copied()
            .map(|key| {
                let (min, max) = key.range();
                let slider = cx.new(|_| SliderState::new().min(min).max(max).step(1.));
                cx.subscribe(
                    &slider,
                    move |this, _, event: &SliderEvent, cx| match event {
                        SliderEvent::Change(value) => {
                            this.adjust(key, value.start().round() as i32, cx)
                        }
                        SliderEvent::Release(_) => this.release_slider(cx),
                    },
                )
                .detach();
                slider
            })
            .collect();
        let e = Self {
            baseline: rebase::Baseline {
                revision: open.revision,
                settings: open.settings.clone(),
            },
            startup_legacy: open.startup_legacy,
            cli_path: open.cli_path,
            default_storage: open.default_storage,
            default_backup: open.default_backup,
            draft: open.settings,
            boxes: open.boxes,
            mappings: open.mappings,
            box_info: open.box_info,
            box_popup: None,
            targets: open.targets,
            page: Page::Style,
            style_page: StylePage::Box,
            search: Default::default(),
            scrolls: Default::default(),
            scope: open.scope,
            sliders,
            fields,
            selected: None,
            sorting: None,
            menu: None,
            dialog: None,
            backups: None,
            importing: false,
            collection: None,
            recording: false,
            dark,
            message: String::new(),
            failure: false,
            saving: false,
            show_undo: false,
            autosave: Default::default(),
            hosted,
            focus,
        };
        e.sync_sliders(window, cx);
        e.set_text(Field::Exclude, e.draft.rules.exclude.clone(), window, cx);
        e.set_text(Field::Days, e.draft.backup_days.to_string(), window, cx);
        e
    }

    fn input(&self, field: Field) -> &Entity<InputState> {
        &self.fields[field as usize]
    }
    fn text(&self, field: Field, cx: &App) -> String {
        self.input(field).read(cx).value().trim().to_owned()
    }
    fn set_text(&self, field: Field, value: String, window: &mut Window, cx: &mut App) {
        self.input(field)
            .update(cx, |f, cx| f.set_value(value, window, cx));
    }
    fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let returning = self.box_detail() && page == Page::Manage;
        self.finish_fields(cx);
        if !matches!(page, Page::Style | Page::Interaction) {
            self.scope = None;
        }
        self.box_popup = None;
        self.sorting = None;
        self.page = page;
        self.message.clear();
        self.recording = false;
        self.menu = None;
        self.dialog = None;
        self.collection = None;
        self.leave_rule(cx);
        self.search.clear_highlight();
        if !returning {
            self.scrolls[self.scroll_id()].set_offset(Point::default());
        }
        window.focus(&self.focus, cx);
        self.sync_sliders(window, cx);
        if page == Page::Backups && self.hosted {
            self.request(Management::ListBackups, cx);
        }
        cx.notify();
    }
    fn select_scope(&mut self, scope: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if scope.is_some_and(|id| !self.boxes.iter().any(|b| b.0 == id)) {
            self.report("盒子列表已变化，请重新打开设置。", true, cx);
            return;
        }
        self.scope = scope;
        self.show(Page::Style, window, cx);
    }
    fn report(&mut self, message: impl Into<String>, failure: bool, cx: &mut Context<Self>) {
        self.message = message.into();
        self.failure = failure;
        self.show_undo = false;
        cx.notify();
    }
    fn request(&mut self, command: Management, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if !self.hosted {
            self.report("独立预览中不执行桌面操作。", false, cx);
            return;
        }
        self.finish_fields(cx);
        if self.defer_request(command.clone()) {
            cx.notify();
            return;
        }
        self.saving = true;
        self.message.clear();
        if matches!(command, Management::ListBackups) {
            self.backups = None;
        }
        self.importing = matches!(command, Management::ImportConfig(_));
        emit(EditorEvent::Manage(command));
        cx.notify();
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(popup) = &self.box_popup {
            return popup.key(event, cx);
        }
        if self.saving || self.fields.iter().any(|v| v.read(cx).is_composing()) {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if self.recording {
            if key == "escape" {
                self.recording = false;
            } else if let Some(text) = hotkey(key, modifiers) {
                self.recording = false;
                self.draft.hotkey = true;
                self.draft.hotkey_text = text;
                self.changed(cx);
            } else {
                self.report(
                    "按 Ctrl、Alt、Shift 或 Win 加字母、数字或功能键。Esc 取消。",
                    true,
                    cx,
                );
            }
        } else {
            match key {
                "escape" if self.menu.take().is_some() => {}
                "escape" if self.collection.take().is_some() => {}
                "escape" if self.dialog.take().is_some() => {}
                "escape" if self.selected.is_some() => self.cancel_rule(cx),
                "escape" if !self.text(Field::Search, cx).is_empty() => {
                    self.set_text(Field::Search, String::new(), window, cx)
                }
                "escape" if self.box_detail() => self.show(Page::Manage, window, cx),
                "escape" => {
                    if self.may_close(cx) {
                        window.remove_window();
                    }
                }
                "z" if modifiers.control
                    && self.dialog.is_none()
                    && self.collection.is_none()
                    && self.selected.is_none()
                    && !self
                        .fields
                        .iter()
                        .any(|field| field.read(cx).focus_handle(cx).is_focused(window)) =>
                {
                    self.undo_settings(window, cx)
                }
                "s" if modifiers.control && self.dialog.is_none() => self.finish_fields(cx),
                _ => return,
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn refresh(&mut self, open: Opening, window: &mut Window, cx: &mut Context<Self>) {
        self.stash(cx);
        let rules_changed = self.baseline.settings.rules.entries != open.settings.rules.entries;
        let intended = self.rebase_pending(&open);
        let before = self.draft.clone();
        let Some(conflicts) = self.baseline.refresh(&mut self.draft, &open) else {
            return;
        };
        self.startup_legacy = open.startup_legacy;
        self.cli_path = open.cli_path;
        self.default_storage = open.default_storage;
        self.default_backup = open.default_backup;
        self.saving = false;
        self.menu = None;
        self.box_popup = None;
        if !matches!(self.dialog, Some(Dialog::Report(..))) {
            self.dialog = None;
        }
        self.collection = None;
        // BackupInfo describes a difference from the host layout at the time
        // it was requested. Never offer restoration from an obsolete diff.
        self.backups = None;
        self.update_boxes(open.boxes, open.targets, open.mappings, open.box_info);
        if before.theme != self.draft.theme {
            self.dark = apply_theme(self.draft.theme, window.appearance(), cx);
        }
        if rules_changed {
            self.sorting = None;
            self.selected = None;
        }
        if before.rules.exclude != self.draft.rules.exclude {
            self.set_text(Field::Exclude, self.draft.rules.exclude.clone(), window, cx);
        }
        if before.backup_days != self.draft.backup_days {
            self.set_text(Field::Days, self.draft.backup_days.to_string(), window, cx);
        }
        if !conflicts.is_empty() {
            self.dialog = Some(Dialog::Report(
                "设置已在桌面更改",
                format!(
                    "{}存在同时修改的项目。冲突处已采用桌面的最新值，其余修改仍然保留。",
                    conflicts.join("、")
                ),
            ));
        }
        self.sync_sliders(window, cx);
        if self.after_refresh(intended, !conflicts.is_empty(), cx) {
            window.remove_window();
            return;
        }
        if self.page == Page::Backups && self.hosted {
            self.request(Management::ListBackups, cx);
        }
        cx.notify();
    }
    fn receive(&mut self, command: CommandToEditor, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            CommandToEditor::Refresh(open) => self.refresh(*open, window, cx),
            CommandToEditor::BoxInfo(info) => {
                if self.box_info == info {
                    return;
                }
                self.box_popup = None;
                self.box_info = info;
                cx.notify();
            }
            CommandToEditor::PreviewDesktop => {
                window.activate_window();
                if self.saving {
                    self.report("正在处理上一项操作，请稍后再试。", true, cx);
                    return;
                }
                self.box_popup = None;
                self.menu = None;
                self.recording = false;
                self.collection = None;
                window.focus(&self.focus, cx);
                self.request(Management::Organize, cx);
            }
            CommandToEditor::Migration => {
                window.activate_window();
                if self.draft.storage_root.is_empty() && self.default_storage.is_none() {
                    self.show(Page::General, window, cx);
                    self.report("请先指定可用的收纳根目录，再从盒子预览迁移。", false, cx);
                } else {
                    self.show(Page::Manage, window, cx);
                    self.request(Management::PreviewMigration, cx);
                }
            }
            CommandToEditor::Show(scope) => {
                self.select_scope(scope, window, cx);
                window.activate_window();
            }
            CommandToEditor::Applied(open) => self.applied(*open, window, cx),
            CommandToEditor::Rejected(revision, message) => {
                self.rejected(revision, message, window, cx)
            }
            CommandToEditor::Done => {
                self.saving = false;
                cx.notify();
            }
            CommandToEditor::Report(message) => {
                self.saving = false;
                self.collection = None;
                self.menu = None;
                self.dialog = Some(Dialog::Report("文件操作明细", message));
                cx.notify();
            }
            CommandToEditor::Error(message) => {
                self.saving = false;
                self.report(message, true, cx);
            }
            CommandToEditor::Notice(message) => {
                self.saving = false;
                self.collection = None;
                self.report(message, false, cx);
            }
            CommandToEditor::Backups(backups) => {
                self.saving = false;
                if self.importing {
                    self.dialog = backups.first().cloned().map(Dialog::Restore);
                    self.importing = false;
                }
                self.backups = Some(backups);
                cx.notify();
            }
            CommandToEditor::Collection(items, unmatched) => {
                self.saving = false;
                self.collection = Some(Collection::new(items, unmatched));
                self.scrolls[self.scroll_id()].set_offset(Point::default());
                self.menu = None;
                cx.notify();
            }
        }
    }
}

fn hotkey(key: &str, m: Modifiers) -> Option<String> {
    let value = key.to_ascii_uppercase();
    if !(m.control || m.alt || m.shift || m.platform)
        || !(value.len() == 1 && value.as_bytes()[0].is_ascii_alphanumeric()
            || value
                .strip_prefix('F')
                .and_then(|n| n.parse::<u8>().ok())
                .is_some_and(|n| (1..=24).contains(&n)))
    {
        return None;
    }
    let mut parts = Vec::new();
    if m.platform {
        parts.push("Win");
    }
    if m.control {
        parts.push("Ctrl");
    }
    if m.alt {
        parts.push("Alt");
    }
    if m.shift {
        parts.push("Shift");
    }
    parts.push(&value);
    Some(parts.join("+"))
}

fn main() {
    let hosted = std::env::args().any(|a| a == "--hosted");
    let lab = std::env::args().any(|a| a == "--lab");
    if !hosted && !lab {
        return;
    }
    let layout_file = std::env::args_os()
        .skip_while(|a| a != "--layout-file")
        .nth(1)
        .map(PathBuf::from)
        .filter(|path| !lab || window_dpi::lab_layout(path));
    let (send, receive) = async_channel::unbounded();
    let opening = if hosted {
        let mut line = String::new();
        if io::stdin().read_line(&mut line).is_err() {
            return;
        }
        let Ok(initial) = serde_json::from_str(&line) else {
            return;
        };
        std::thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                let Ok(cmd) = serde_json::from_str::<CommandToEditor>(&line) else {
                    break;
                };
                if send.send_blocking(cmd).is_err() {
                    break;
                }
            }
        });
        initial
    } else {
        Opening {
            revision: 0,
            startup_legacy: false,
            cli_path: Default::default(),
            default_backup: r"C:\Users\Demo\AppData\Local\PomDesk\v0.2\history".into(),
            default_storage: Some(r"C:\Users\Demo\PomDeskFiles".into()),
            system: None,
            settings: Settings::default(),
            scope: None,
            boxes: vec![
                (1, "Active".into()),
                (2, "快捷方式".into()),
                (3, "Workspace".into()),
                (4, "图片".into()),
            ],
            mappings: BTreeMap::from([
                (1, "D:\\Active".into()),
                (3, "D:\\Workspace".into()),
                (4, "D:\\图片".into()),
            ]),
            box_info: BTreeMap::from([
                (
                    1,
                    BoxInfo {
                        tab_count: 1,
                        kind: BoxKind::Mapped,
                        can_open: true,
                        offline: false,
                    },
                ),
                (
                    2,
                    BoxInfo {
                        tab_count: 6,
                        kind: BoxKind::Storage,
                        can_open: true,
                        offline: false,
                    },
                ),
                (
                    3,
                    BoxInfo {
                        tab_count: 1,
                        kind: BoxKind::Mapped,
                        can_open: true,
                        offline: false,
                    },
                ),
                (
                    4,
                    BoxInfo {
                        tab_count: 1,
                        kind: BoxKind::Mapped,
                        can_open: true,
                        offline: false,
                    },
                ),
            ]),
            targets: vec!["快捷方式".into()],
        }
    };
    let hidden =
        cfg!(feature = "snapshots") && lab && std::env::var_os("POMDESK_OFFSCREEN").is_some();
    if !hidden && lab && std::env::var_os("POMDESK_OFFSCREEN").is_some() {
        return;
    }
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let (bounds, display_id) = read_bounds(layout_file.as_deref(), cx);
            let restore = display_id.map(|_| bounds.get_bounds());
            let options = WindowOptions {
                window_bounds: Some(bounds),
                display_id,
                titlebar: Some(TitlebarOptions {
                    title: Some("PomDesk 设置中心".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_background: WindowBackgroundAppearance::MicaBackdrop,
                window_min_size: Some(size(px(800.), px(560.))),
                show: !hidden,
                focus: !hidden,
                ..Default::default()
            };
            let task = gpui_kit::open_window(options, cx, move |win, cx| {
                if let Some(saved) = restore {
                    window_dpi::restore(win, saved);
                    win.bounds_changed(cx);
                }
                window_dpi::install(win);
                cx.new(|cx| Editor::new(opening, hosted, layout_file, win, cx))
            });
            cx.spawn(async move |cx: &mut AsyncApp| {
                let (handle, editor) = task.await.expect("settings window");
                let main_window = handle.window_id();
                cx.update(|cx| {
                    cx.on_window_closed(move |cx, id| {
                        if id == main_window {
                            cx.quit();
                        }
                    })
                    .detach()
                });
                if hosted {
                    emit(EditorEvent::Ready);
                }
                #[cfg(feature = "snapshots")]
                if hidden {
                    lab::run(handle, &editor, cx).await;
                }
                if !hosted {
                    return;
                }
                while let Ok(cmd) = receive.recv().await {
                    if handle
                        .update(cx, |_, win, cx| {
                            editor.update(cx, |e, cx| e.receive(cmd, win, cx));
                            #[cfg(feature = "snapshots")]
                            if hidden {
                                lab::check_reply(&editor, win, cx);
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
