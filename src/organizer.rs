use super::*;
use crate::{
    history,
    preferences::{
        BoxInfo, BoxKind, CommandToEditor as Reply, EditorEvent, Management as M, Opening,
    },
};
use std::{collections::BTreeMap, io};

fn describe(group: &Group, catalog: &Catalog) -> BoxInfo {
    let current = group.current();
    let available = current.root().and_then(|p| catalog.available(p));
    let kind = match current.content {
        Content::Folder(_) => BoxKind::Mapped,
        Content::Managed(_) => BoxKind::Storage,
        Content::Notes(_) => BoxKind::Notes,
        Content::Recent => BoxKind::Recent,
        Content::Links(_) => BoxKind::Legacy,
    };
    BoxInfo {
        tab_count: group.tabs.len(),
        kind,
        offline: kind == BoxKind::Mapped && available == Some(false),
        can_open: available == Some(true),
    }
}

fn mapping_index(group: &Group, original: &str) -> std::result::Result<usize, &'static str> {
    match &group.current().content {
        Content::Folder(root) if root == Path::new(original) => Ok(group.active),
        _ => Err("当前映射已更改，请重新选择文件夹。"),
    }
}

impl Desk {
    pub(super) fn prepare_wall(&mut self) {
        if self
            .layout
            .groups
            .iter()
            .any(|g| !self.display_settings().style(g.id).blur)
        {
            if self.original.is_none() {
                self.original = Some(wallpaper::prepare(
                    self.screens.clone(),
                    self.hub.0 as isize,
                    host::WALL,
                    false,
                    self.lab,
                ));
            }
        } else {
            self.original = None;
            self.sharp.clear();
        }
    }

    pub(super) fn display_settings(&self) -> &Settings {
        self.editor
            .as_ref()
            .and_then(|s| s.preview.as_ref())
            .unwrap_or(&self.settings)
    }
    pub(super) fn box_info(&self) -> BTreeMap<u64, BoxInfo> {
        self.layout
            .groups
            .iter()
            .map(|group| (group.id, describe(group, &self.catalog)))
            .collect()
    }
    fn opening(&self, scope: Option<u64>) -> Opening {
        let mut targets: Vec<_> = self
            .layout
            .groups
            .iter()
            .flat_map(|g| &g.tabs)
            .filter(|t| matches!(t.content, Content::Managed(_) | Content::Links(_)))
            .map(|t| t.title.clone())
            .collect();
        targets.sort();
        targets.dedup();
        Opening {
            default_backup: history::default_directory(&self.dir).display().to_string(),
            default_storage: self.default_storage().map(|p| p.display().to_string()),
            revision: self.editor_revision,
            startup_legacy: !self.lab && system::needs_startup_migration(),
            cli_path: if self.lab {
                Default::default()
            } else {
                crate::cli_path::status()
            },
            system: (!self.lab).then(|| (system::startup_enabled(), self.hotkey)),
            settings: self.settings.editable(),
            boxes: self
                .layout
                .groups
                .iter()
                .map(|g| (g.id, g.current().title.clone()))
                .collect(),
            scope,
            box_info: self.box_info(),
            mappings: self
                .layout
                .groups
                .iter()
                .filter_map(|g| {
                    if let Content::Folder(p) = &g.current().content {
                        Some((g.id, p.display().to_string()))
                    } else {
                        None
                    }
                })
                .collect(),
            targets,
        }
    }
    pub(super) unsafe fn refresh_editor(&mut self) {
        if self.editor.is_none() {
            return;
        }
        self.editor_revision += 1;
        let data = self.opening(None);
        if let Some(editor) = &mut self.editor {
            editor.original = data.settings.clone();
            // The editor rebases pending changes against this exact revision.
            // Until its reply, deactivated overrides must no longer win.
            let revert = editor
                .preview
                .take()
                .is_some_and(|draft| draft != data.settings);
            editor.tell(Reply::Refresh(Box::new(data)));
            if revert {
                self.unfolded = None;
                self.prepare_wall();
                self.sync_catalog(false);
                self.request_render();
            }
        }
    }
    pub(super) unsafe fn edit_settings(&mut self, scope: Option<u64>) -> Result<()> {
        if let Some(s) = &self.editor {
            s.tell(Reply::Show(scope));
            return Ok(());
        }
        if self.above.is_some() {
            self.toggle_above()?;
        }
        let opening = self.opening(scope);
        match crate::settings_bridge::Session::start(
            self.hub,
            opening,
            self.lab,
            &self.dir.join("editor-window.json"),
        ) {
            Ok(session) => {
                self.editor = Some(session);
                self.sync_catalog(false);
            }
            Err(e) => self.report(&format!(
                "无法打开设置中心，请确认 pomdesk-settings.exe 位于程序目录。{e}"
            )),
        }
        Ok(())
    }
    pub(super) fn tell(&self, cmd: Reply) {
        if let Some(session) = &self.editor {
            session.tell(cmd);
        }
    }
    pub(super) unsafe fn settings_event(&mut self) -> Result<()> {
        let Some(session) = &self.editor else {
            return Ok(());
        };
        let (events, closed) = session.drain();
        let mut repaint = false;
        for event in events {
            let Some(session) = &mut self.editor else {
                break;
            };
            match event {
                EditorEvent::Manage(command) => {
                    if self.isolated {
                        println!("MANAGE {command:?}");
                    }
                    let deferred = (!self.isolated && matches!(command, M::OpenFolder(_)))
                        || matches!(
                            command,
                            M::Organize | M::PreviewMigration | M::CheckUpdates | M::UpdateFrom(_)
                        );
                    match self.manage(command) {
                        Err(e) => self.tell(Reply::Error(e)),
                        Ok(()) if !deferred => self.tell(Reply::Done),
                        Ok(()) => {}
                    }
                    repaint = true;
                }
                EditorEvent::Ready => session.ready = true,
                EditorEvent::Preview(revision, draft) => {
                    if revision == self.editor_revision && draft.validate().is_ok() {
                        session.preview = Some(draft);
                        repaint = true;
                    }
                }
                EditorEvent::Save(revision, mut next) => {
                    if revision != self.editor_revision {
                        // A Refresh carrying the new revision is already in the
                        // pipe. Never apply this older edit on top of it.
                        continue;
                    }
                    let merged =
                        self.settings
                            .merge_draft(&session.original, &mut next, &self.layout);
                    let save =
                        merged.and_then(|_| self.apply_settings(self.layout.clone(), next, false));
                    if let Some(session) = &mut self.editor {
                        session.preview = None;
                        session.original = self.settings.editable();
                    }
                    if self.isolated && std::env::var_os("POMDESK_TEST_EDITOR").is_some() {
                        println!("APPLY revision={revision} ok={}", save.is_ok());
                    }
                    match save {
                        Err(e) => self.tell(Reply::Rejected(revision, e)),
                        Ok(()) => self.tell(Reply::Applied(Box::new(self.opening(None)))),
                    }
                    repaint = true;
                }
            }
        }
        if let Some(session) = &self.editor {
            if self.isolated && std::env::var_os("POMDESK_TEST_EDITOR").is_some() {
                println!(
                    "EDITOR ready={} preview={} closed={}",
                    session.ready,
                    session.preview.is_some(),
                    closed
                );
            }
            if closed {
                let ready = session.ready;
                // Release any extra root listings retained for box management.
                repaint = true;
                self.editor.take();
                self.files.preview = None;
                if !ready {
                    self.report("设置中心未能启动，当前配置保持不变。");
                }
            }
        }
        if repaint {
            self.unfolded = None;
            self.prepare_wall();
            self.sync_catalog(false);
            self.loaded();
            self.paint(None)?;
        }
        Ok(())
    }
    fn backups(&self, first: Option<&HashSet<String>>) -> io::Result<()> {
        let mut entries = history::list(&self.dir, &self.layout, &self.settings)?;
        if let Some(existing) = first {
            entries.sort_by_key(|entry| existing.contains(&entry.id));
        }
        self.tell(Reply::Backups(entries));
        Ok(())
    }
    unsafe fn history(&mut self, command: M) -> io::Result<()> {
        self.writer.commit(&self.layout, &self.settings)?;
        match command {
            M::ListBackups | M::Restore => self.backups(None)?,
            M::Backup => {
                history::manual(&self.dir, &self.layout, &self.settings)?;
                self.backups(None)?;
                self.report("已创建手动备份。");
            }
            M::DeleteBackup(id) => {
                history::remove(&self.dir, &self.settings, &id)?;
                self.backups(None)?;
            }
            M::RestoreBackup(id) => {
                let (layout, settings) = history::restore(
                    &self.dir,
                    &self.layout,
                    &self.settings,
                    &id,
                    self.default_storage().as_deref(),
                )?;
                self.apply_settings(layout, settings, true)
                    .map_err(io::Error::other)?;
                self.refresh_editor();
                self.backups(None)?;
                self.report("已恢复布局和设置。文件位置保持不变。");
            }
            M::ExportConfig(path) if self.permitted(Path::new(&path)) => {
                history::export(&self.layout, &self.settings, Path::new(&path))?;
                self.report("配置已导出。");
            }
            M::ImportConfig(path) if self.permitted(Path::new(&path)) => {
                let existing = history::list(&self.dir, &self.layout, &self.settings)?
                    .into_iter()
                    .map(|e| e.id)
                    .collect();
                history::import(
                    &self.dir,
                    &self.settings,
                    Path::new(&path),
                    self.default_storage().as_deref(),
                )?;
                self.backups(Some(&existing))?;
                self.report("已导入备份。请先预览差异，再选择恢复。");
            }
            _ => return Err(io::Error::other("测试配置不允许操作该路径。")),
        }
        Ok(())
    }
    pub(super) unsafe fn manage(&mut self, command: M) -> std::result::Result<(), String> {
        if self.files.busy()
            && matches!(
                command,
                M::RestoreBackup(_)
                    | M::Dissolve(_)
                    | M::ChangeMapping(..)
                    | M::Undo
                    | M::Collect(_)
                    | M::PreviewMigration
                    | M::Organize
            )
        {
            return Err("正在处理上一批文件，请稍后再试。".into());
        }
        let at = self.screens[0].area.center();
        let error = |e: Error| e.to_string();
        match command {
            M::New | M::Map | M::NewNotes | M::Undo => {
                let action = match command {
                    M::New => Action::New,
                    M::Map => Action::Map,
                    M::NewNotes => Action::NewNotes,
                    _ => Action::Undo,
                };
                if !self.isolated || matches!(action, Action::Undo | Action::NewNotes) {
                    self.action(0, Hit::Blank, at, action).map_err(error)?;
                }
            }
            M::MapPath(path) => self.map(None, at, path.into()).map_err(error)?,
            M::ChangeMapping(id, original, path) => {
                let group = self.layout.group(id).ok_or("找不到该盒子")?;
                // The active tab may have changed while the picker was open.
                let index = mapping_index(group, &original)?;
                self.map(Some((id, Some(index))), at, path.into())
                    .map_err(error)?;
            }
            M::Reconnect(id) => {
                let group = self.layout.group(id).ok_or("找不到该盒子")?;
                let Content::Folder(root) = &group.current().content else {
                    return Err("当前页不是映射文件夹。".into());
                };
                if self.catalog.available(root) == Some(false) {
                    self.catalog.scan(root.clone());
                }
            }
            M::OpenFolder(id) => {
                let root = self
                    .layout
                    .group(id)
                    .and_then(|g| g.current().root())
                    .filter(|p| self.catalog.available(p) == Some(true) && self.permitted(p))
                    .ok_or("文件夹暂时不可用。")?;
                if self.isolated {
                    println!("OPEN {}", root.display());
                } else {
                    self.editor
                        .as_ref()
                        .ok_or("设置中心已关闭。")?
                        .open_folder(root.to_owned())
                        .map_err(|e| e.to_string())?;
                }
            }
            M::Dissolve(id) => {
                if !self.isolated {
                    self.action(id, Hit::Blank, at, Action::Remove)
                        .map_err(error)?;
                }
            }
            M::RenameBox(id, title) => {
                let old = self.layout.clone();
                if let Some(g) = old.group(id) {
                    self.rename_tab(id, g.active, title);
                }
                self.changed(old).map_err(error)?;
            }
            M::ResetBox(id) => {
                let mut next = self.settings.clone();
                next.boxes.remove(&id);
                next.custom_fonts.remove(&id);
                self.apply_settings(self.layout.clone(), next, false)?;
                self.refresh_editor();
            }
            M::ReorderDesktop => {
                if self.lab {
                    return Err("隔离配置不会修改真实桌面的图标位置。".into());
                }
                if self.quiet.is_some() {
                    self.reveal_desktop();
                    self.paint(None).map_err(error)?;
                }
                let occupied = self.panels.values().map(|p| p.rect).collect::<Vec<_>>();
                let status = crate::surface::arrange(&occupied, &self.screens)?;
                self.report(&status);
            }
            M::Organize | M::PreviewMigration => {
                self.preview_candidates(matches!(command, M::PreviewMigration))?
            }
            M::Collect(paths) => self.submit_collection(paths)?,
            M::UndoFiles => self.undo_files(),
            M::CheckUpdates => self.check_update(None),
            M::UpdateFrom(zip) => self.check_update(Some(zip.into())),
            M::SetCliPath(enabled) => {
                if self.lab {
                    return Err("隔离模式不会修改用户 PATH。".into());
                }
                let result = crate::cli_path::set(enabled);
                self.refresh_editor();
                result.map_err(|e| format!("无法修改用户 PATH。{e:#}"))?;
                self.report("用户 PATH 已更新。请重新启动终端或 Agent。");
            }
            M::MigrateStartup => {
                if self.lab || !system::needs_startup_migration() {
                    return Err("没有可升级的旧版启动项。".into());
                }
                system::set_startup(true).map_err(|e| e.to_string())?;
                self.refresh_editor();
                self.report("登录时将启动当前版本。");
            }
            M::LastReport => self.tell(Reply::Report(self.files.last.clone())),
            M::Startup | M::Hotkey => self.tell(Reply::Show(None)),
            command => self.history(command).map_err(|e| e.to_string())?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};

    fn collect(catalog: &mut Catalog) -> bool {
        let start = Instant::now();
        let mut changed = false;
        while !catalog.idle() {
            changed |= catalog.collect().availability_changed;
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        changed
    }

    #[test]
    fn box_management_tracks_active_root_and_reconnection() {
        let sample = tempfile::tempdir().unwrap();
        let root = sample.path().join("mapping");
        let mut group = Group {
            id: 1,
            rect: Placement {
                display: String::new(),
                x: 0,
                y: 0,
                w: 400,
                h: 200,
            },
            folded: true,
            tabs: vec![
                Tab::new(
                    "收纳".into(),
                    Content::Managed(root.with_extension("storage")),
                ),
                Tab::new("映射".into(), Content::Folder(root.clone())),
            ],
            active: 1,
        };
        let mut catalog = Catalog::new(HWND::default());
        fs::File::create_new(&root).unwrap();
        catalog.scan(root.clone());
        let pending = describe(&group, &catalog);
        assert!(!pending.offline && !pending.can_open);
        assert!(collect(&mut catalog));
        let failed = describe(&group, &catalog);
        assert_eq!(failed.tab_count, 2);
        assert_eq!(failed.kind, BoxKind::Mapped);
        assert!(failed.offline && !failed.can_open);
        fs::remove_file(&root).unwrap();
        catalog.scan(root.clone());
        assert!(!collect(&mut catalog));
        assert!(!root.exists());
        fs::create_dir(&root).unwrap();
        catalog.scan(root.clone());
        assert!(collect(&mut catalog));
        let recovered = describe(&group, &catalog);
        assert!(recovered.can_open && !recovered.offline);
        let original = root.to_str().unwrap();
        assert_eq!(mapping_index(&group, original), Ok(1));
        group.active = 0;
        assert!(mapping_index(&group, original).is_err());
        catalog.scan(group.current().root().unwrap().to_owned());
        assert!(collect(&mut catalog));
        let storage = describe(&group, &catalog);
        assert_eq!(storage.kind, BoxKind::Storage);
        assert!(!storage.offline && !storage.can_open);
        group.tabs[0].content = Content::Folder(root.with_extension("other"));
        assert!(mapping_index(&group, original).is_err());
        drop(catalog);
        sample.close().unwrap();
    }
}
