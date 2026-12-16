use super::*;
use crate::{preferences::CommandToEditor, updates};
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

enum Reply {
    Check(Option<crate::update_protocol::Release>),
    Install(updates::Package),
}
#[derive(Default)]
pub(super) struct Updates(Option<Receiver<anyhow::Result<Reply>>>);

impl Desk {
    pub(super) unsafe fn report(&self, text: &str) {
        if self.lab {
            println!("NOTICE {text}");
        }
        if let Some(editor) = &self.editor {
            editor.tell(CommandToEditor::Notice(text.into()));
        } else if !self.lab {
            ui::notify(self.hub, text);
        }
    }
    pub(super) unsafe fn refresh_schedule(&mut self) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut next = u64::MAX;
        let mut due = Vec::new();
        let mut dates = false;
        for tab in self
            .layout
            .groups
            .iter_mut()
            .flat_map(|g| g.tabs.iter_mut())
        {
            dates |= tab.order.dates;
            if let Content::Notes(notes) = &mut tab.content {
                for note in notes.iter_mut().filter(|n| !n.done) {
                    if let Some(at) = note.remind_at {
                        if at <= now {
                            due.push(format!("{} · {}", tab.title, note.text));
                            note.remind_at = None;
                        } else {
                            next = next.min(at);
                        }
                    }
                }
            }
        }
        if !due.is_empty() {
            let text = due.join("\n");
            self.writer.save(&self.layout, &self.settings);
            if self.tray_ok || self.lab {
                self.report(&text);
            } else {
                self.notice = Some(text);
            }
            self.request_render();
        }
        self.stop(T_REMIND);
        if next < u64::MAX {
            self.timer(T_REMIND, ((next - now).min(86_400) * 1000) as u32);
        }
        self.stop(T_MIDNIGHT);
        if dates {
            let local = windows::Win32::System::SystemInformation::GetLocalTime();
            let seconds = u32::from(local.wHour) * 3600
                + u32::from(local.wMinute) * 60
                + u32::from(local.wSecond);
            self.timer(T_MIDNIGHT, (86401 - seconds) * 1000);
        }
    }
    pub(super) unsafe fn toggle_above(&mut self) -> Result<()> {
        if self.lab || (self.above.is_none() && self.layout.groups.is_empty()) {
            return Ok(());
        }
        self.cancel();
        self.quiet.take();
        if self.above.is_some() {
            self.panels.clear();
            self.above.take();
        } else {
            self.above = Some(system::show(&self.screens)?);
        }
        self.bind()
    }
    pub(super) unsafe fn restore_hotkey(&mut self) {
        if !self.lab && self.settings.hotkey {
            self.hotkey = system::set_hotkey(self.hub, Some(&self.settings.hotkey_text)).is_ok();
            if !self.hotkey {
                self.settings.hotkey = false;
                self.notice = Some("临时置顶快捷键不可用，请在设置中更换。".into());
            }
        }
    }
    pub(super) unsafe fn save_settings(&self) -> bool {
        match self.writer.commit(&self.layout, &self.settings) {
            Ok(()) => true,
            Err(e) => {
                self.report(&format!("设置保存失败。{e}"));
                false
            }
        }
    }
    pub(super) unsafe fn apply_settings(
        &mut self,
        mut layout: Layout,
        mut settings: Settings,
        restore: bool,
    ) -> std::result::Result<(), String> {
        if self.files.busy()
            && (restore
                || self.settings.storage_root != settings.storage_root
                || self.settings.rules != settings.rules)
        {
            return Err("正在处理文件，请稍后再更改收纳目录或规则。".into());
        }
        let recent = layout
            .groups
            .iter()
            .flat_map(|g| {
                g.tabs.iter().enumerate().filter_map(move |(i, t)| {
                    matches!(t.content, Content::Recent).then_some((g.id, i))
                })
            })
            .collect::<Vec<_>>();
        if settings.recent && recent.is_empty() {
            let screen = &self.screens[0];
            let at = screen.area.center();
            let dpi = screen.dpi;
            let place = screen.place(R::new(
                at.x - scale(160, dpi),
                at.y - scale(14, dpi),
                scale(384, dpi),
                scale(244, dpi),
            ));
            if layout.add_group(place, Tab::new("最近使用".into(), Content::Recent)) == 0 {
                return Err("盒子数量已达到上限，请先解散一个盒子。".into());
            }
        }
        if !settings.recent {
            for &(id, i) in recent.iter().rev() {
                if layout.group(id).is_some_and(|g| g.tabs.len() > 1) {
                    layout.remove_tab(id, i);
                } else {
                    layout.remove_group(id);
                }
            }
        }
        settings.boxes.retain(|id, _| layout.group(*id).is_some());
        settings
            .custom_fonts
            .retain(|id, _| layout.group(*id).is_some());
        layout.displays.retain(&layout.groups);
        layout.validate().map_err(str::to_string)?;
        settings.validate().map_err(str::to_string)?;
        if (!restore && self.settings.storage_root != settings.storage_root)
            || settings.rules.realtime
            || settings.rules.startup
        {
            self.validate_storage(&settings)?;
        }
        if !settings.backup_path.is_empty() && !self.permitted(Path::new(&settings.backup_path)) {
            return Err("测试备份目录必须在隔离配置内。".into());
        }
        crate::displays::activate(&mut layout, &self.screens);
        let switch = !self.lab
            && (settings.hotkey != self.hotkey
                || settings.hotkey_text != self.settings.hotkey_text);
        let prev = self.hotkey.then_some(self.settings.hotkey_text.as_str());
        let current = if self.lab {
            false
        } else {
            system::startup_enabled()
        };
        if self.lab {
            settings.login_startup = false;
            settings.hotkey = false;
        }
        let change_start = !self.lab
            && (restore || settings.login_startup != self.settings.login_startup)
            && settings.login_startup != current;
        if !change_start {
            settings.login_startup = current;
        }
        let mut startup = None;
        if switch {
            if self.hotkey {
                system::set_hotkey(self.hub, None).map_err(|e| e.to_string())?;
            }
            if settings.hotkey && system::set_hotkey(self.hub, Some(&settings.hotkey_text)).is_err()
            {
                if prev.is_some() {
                    let _ = system::set_hotkey(self.hub, prev);
                }
                return Err("无法注册这个快捷键，请检查它是否已被占用。".into());
            }
        }
        let save = (|| {
            if change_start {
                startup = Some(system::set_startup(settings.login_startup)?);
            }
            self.writer.commit(&layout, &settings)
        })();
        if let Err(error) = save {
            if switch {
                let _ = system::set_hotkey(self.hub, None);
                if prev.is_some() {
                    let _ = system::set_hotkey(self.hub, prev);
                }
            }
            if let Some(change) = startup {
                if let Err(rollback) = change.rollback() {
                    return Err(format!(
                        "设置保存失败，启动项也未能恢复。{error}。{rollback}"
                    ));
                }
            }
            return Err(format!("设置未保存。{error}"));
        }
        let rewatch = restore
            || settings.rules != self.settings.rules
            || settings.storage_root != self.settings.storage_root;
        self.hotkey = settings.hotkey;
        if settings.double_click_hide != self.settings.double_click_hide {
            self.listen_desktop(settings.double_click_hide);
        }
        self.settings = settings;
        self.layout = layout;
        if restore {
            self.undo.clear();
            self.scroll.clear();
            self.categories.clear();
            self.restore.clear();
            self.navigation = Default::default();
            self.unfolded = None;
            self.fades.clear();
            self.folds.clear();
        }
        self.navigation.retain(&self.layout);
        self.prune();
        if rewatch {
            self.watch_desktop_baseline();
        }
        self.sync_catalog(true);
        self.prepare_wall();
        Ok(())
    }
    pub(super) unsafe fn ensure_recent(&mut self, at: Point) {
        let recent = self
            .layout
            .groups
            .iter()
            .filter_map(|g| {
                g.tabs
                    .iter()
                    .position(|t| matches!(t.content, Content::Recent))
                    .map(|i| (g.id, i))
            })
            .collect::<Vec<_>>();
        if self.settings.recent {
            if let Some(&(id, i)) = recent.first() {
                if let Some(g) = self.layout.group_mut(id) {
                    g.active = i;
                    g.folded = false;
                }
            } else {
                self.add(Tab::new("最近使用".into(), Content::Recent), at);
            }
        } else {
            for (id, i) in recent {
                self.detach_layout(id, Some(i));
            }
        }
    }
    pub(super) unsafe fn check_update(&mut self, path: Option<PathBuf>) {
        if self.lab {
            self.report("隔离配置不会启动更新服务。");
            return;
        }
        if self.updates.0.is_some() {
            self.report("正在检查更新。");
            return;
        }
        self.update_task(move || match path {
            Some(path) => updates::inspect(&path).map(Reply::Install),
            None => updates::check().map(Reply::Check),
        });
    }

    unsafe fn update_task(
        &mut self,
        task: impl FnOnce() -> anyhow::Result<Reply> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.updates.0 = Some(rx);
        let hub = self.hub.0 as isize;
        std::thread::spawn(move || {
            let reply = task();
            if tx.send(reply).is_ok() {
                let _ = PostMessageW(Some(HWND(hub as _)), host::UPGRADE, WPARAM(0), LPARAM(0));
            }
        });
    }
    pub(super) unsafe fn update_result(&mut self) -> Result<()> {
        let Some(rx) = &self.updates.0 else {
            return Ok(());
        };
        let Ok(result) = rx.try_recv() else {
            return Ok(());
        };
        self.updates.0 = None;
        match result {
            Ok(Reply::Check(None)) => self.report(concat!(
                "当前版本 ",
                env!("CARGO_PKG_VERSION"),
                "。更新源没有更高版本。"
            )),
            Ok(Reply::Check(Some(release))) => {
                if release.url.is_none() {
                    self.report(&format!(
                        "发现版本 {}。请从可信来源获取本地包并核对 SHA-256。\n{}",
                        release.version, release.sha256
                    ));
                } else if ui::confirm(
                    self.hub,
                    &format!(
                        "发现 PomDesk {}，从 GitHub 下载并验证签名？\n安装前会再次确认。",
                        release.version
                    ),
                ) {
                    self.report("正在下载并验证更新包。");
                    self.update_task(move || updates::download(release).map(Reply::Install));
                } else {
                    self.report("已取消下载。");
                }
            }
            Err(e) => self.report(&format!("{e:#}")),
            Ok(Reply::Install(package)) => {
                if self.files.busy() {
                    self.report("有文件操作正在进行，请稍后更新。");
                    return Ok(());
                }
                if ui::confirm(self.hub, &package.confirmation()) {
                    let prepared =
                        self.writer
                            .commit(&self.layout, &self.settings)
                            .and_then(|_| {
                                crate::history::checkpoint(&self.dir, &self.layout, &self.settings)
                            });
                    match prepared
                        .map_err(anyhow::Error::from)
                        .and_then(|_| package.install(&self.dir))
                    {
                        Ok(()) => {
                            self.editor.take();
                            self.exit = true;
                        }
                        Err(e) => self.report(&format!("无法启动更新。{e}")),
                    }
                } else {
                    self.report("已取消安装。");
                }
            }
        }
        Ok(())
    }
}
