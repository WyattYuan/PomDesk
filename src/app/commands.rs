use super::*;

impl Desk {
    pub(super) unsafe fn focus_duplicate(&mut self, path: &Path) -> Result<bool> {
        let key = lexical_path_key(path);
        let existing = self.layout.groups.iter().find_map(|g| {
            let i = g
                .tabs
                .iter()
                .position(|t| t.root().is_some_and(|r| lexical_path_key(r) == key))?;
            Some((g.id, i))
        });
        let Some((id, index)) = existing else {
            return Ok(false);
        };
        let g = self.layout.group_mut(id).unwrap();
        let switched = g.active != index;
        g.folded = false;
        g.active = index;
        self.categories.remove(&(id, index));
        self.unfolded = Some(id);
        self.writer.save(&self.layout, &self.settings);
        self.sync_catalog(false);
        if switched {
            self.refresh_editor();
        }
        self.flash = Some(id);
        self.timer(T_FLASH, 430);
        self.paint(None)?;
        if let Some(p) = self.panels.get(&id) {
            p.raise();
        }
        Ok(true)
    }
    pub(super) unsafe fn map(
        &mut self,
        host: Option<(u64, Option<usize>)>,
        at: Point,
        path: PathBuf,
    ) -> Result<()> {
        if lexical_path_key(&path).is_none() || !self.permitted(&path) {
            self.report("请选择有效的文件夹路径。");
            return Ok(());
        }
        if self.focus_duplicate(&path)? {
            return Ok(());
        }
        let old = self.layout.clone();
        let tab = config::folder(path);
        match host {
            None => {
                self.add(tab, at);
            }
            Some((id, None)) => self.append_tab(id, tab),
            Some((id, Some(n))) => {
                if let Some(t) = self.layout.group_mut(id).and_then(|g| g.tabs.get_mut(n)) {
                    if !matches!(t.content, Content::Folder(_) | Content::Managed(_)) {
                        return Ok(());
                    }
                    if let Some(root) = t.root() {
                        if t.title == config::folder(root.to_owned()).title {
                            t.title = tab.title;
                        }
                    }
                    // Reconnecting a managed location does not authorize automatic writes there.
                    t.content = tab.content;
                    t.order.manual.clear();
                    t.order.opens.clear();
                    self.categories.remove(&(id, n));
                    self.scroll.remove(&id);
                }
            }
        }
        self.changed(old)
    }
    pub(super) unsafe fn action(&mut self, id: u64, hit: Hit, at: Point, a: Action) -> Result<()> {
        let old = self.layout.clone();
        let g = old.group(id);
        let index = if let Hit::Tab(i) = hit {
            i
        } else {
            g.map_or(0, |g| g.active)
        };
        let current = g.and_then(|g| g.tabs.get(index));
        let style = self.display_settings().style(id);
        let mut raise = None;
        match a {
            Action::Quit => self.request_exit(),
            Action::ArrangeDesktop => {
                if let Err(error) = self.manage(crate::preferences::Management::ReorderDesktop) {
                    self.report(&error);
                }
                return Ok(());
            }
            Action::CollectDesktop => {
                // Show(None) would leave the current editor page and discard a rule draft.
                if self.editor.is_none() {
                    self.edit_settings(None)?;
                }
                self.tell(crate::preferences::CommandToEditor::PreviewDesktop);
                return Ok(());
            }
            Action::Settings | Action::BoxSettings => {
                return self.edit_settings((a == Action::BoxSettings).then_some(id))
            }
            Action::New | Action::AddTab => {
                let new = a == Action::New;
                let Some(title) = ui::ask(
                    self.hub,
                    if new {
                        "新建普通盒子"
                    } else {
                        "添加普通标签"
                    },
                    if new { "新盒子" } else { "新标签" },
                ) else {
                    return Ok(());
                };
                let Some(tab) = self.create_managed(&title) else {
                    return Ok(());
                };
                if new {
                    raise = self.add(tab, at)
                } else {
                    self.append_tab(id, tab)
                }
            }
            Action::NewNotes => {
                raise = self.add(Tab::new("待办事项".into(), Content::Notes(vec![])), at)
            }
            Action::Recent => {
                self.settings.recent = true;
                self.ensure_recent(at);
                self.save_settings();
            }
            Action::Map | Action::MapTab | Action::ChangeFolder => {
                if let Some(path) = ui::pick(self.hub, true)?.into_iter().next() {
                    let target = match a {
                        Action::Map => None,
                        Action::ChangeFolder => Some((id, Some(index))),
                        _ => Some((id, None)),
                    };
                    return self.map(target, at, path);
                }
            }
            Action::Compact
            | Action::Sort(_)
            | Action::Descending(_)
            | Action::FoldersFirst
            | Action::Dates => {
                let Some(t) = self
                    .layout
                    .group_mut(id)
                    .and_then(|g| g.tabs.get_mut(index))
                else {
                    return Ok(());
                };
                match a {
                    Action::Compact => t.compact = !t.compact,
                    Action::Sort(by) => {
                        if t.order.by != by {
                            t.order.by = by;
                            t.order.descending =
                                matches!(by, Sort::Created | Sort::Modified | Sort::Opens);
                        }
                    }
                    Action::Descending(desc) => t.order.descending = desc,
                    Action::FoldersFirst => t.order.mixed = !t.order.mixed,
                    Action::Dates => t.order.dates = !t.order.dates,
                    _ => unreachable!(),
                }
                self.scroll.remove(&id);
            }
            Action::RestoreTitle | Action::Lock => {
                if g.is_none() {
                    return Ok(());
                }
                let previous = self.settings.clone();
                let custom = self.settings.boxes.entry(id).or_default();
                if a == Action::Lock {
                    custom.locked = Some(!style.locked);
                } else {
                    custom.show_title = Some(true);
                }
                if !self.save_settings() {
                    self.settings = previous;
                }
                self.refresh_editor();
                return self.paint(Some(id));
            }
            Action::Split | Action::Detach => {
                if !style.locked {
                    let moved = self.separate(id, index, a == Action::Split);
                    raise = moved.last().copied();
                }
            }
            Action::Rename => {
                if let Some(tab) = current {
                    if let Some(title) = ui::ask(self.hub, "重命名", &tab.title) {
                        self.rename_tab(id, index, title);
                    }
                }
            }
            Action::Fold => {
                if let Some(g) = self.layout.group_mut(id) {
                    let next = if style.auto_fold {
                        self.unfolded == Some(id)
                    } else {
                        !g.folded
                    };
                    g.folded = next;
                    if style.auto_fold {
                        self.unfolded = (!next).then_some(id);
                    }
                    self.fold_to(id, next);
                }
            }
            Action::RemoveTab | Action::Remove => {
                if let Some(group) = g {
                    let single = (a == Action::RemoveTab).then_some(index);
                    if self.confirm_dissolve(group, single) {
                        self.detach_layout(id, single);
                    }
                }
            }
            Action::Folder => {
                if let Some(path) = self.directory(id, index) {
                    if self.isolated {
                        println!("OPEN {}", path.display());
                    } else {
                        self.shell_work(shell::Work::Open(path));
                    }
                }
            }
            Action::Undo => {
                if let Some(prev) = self.undo.pop() {
                    self.layout = prev.layout;
                    if let Some((before, after)) = prev.rules {
                        if self.settings.rules == after {
                            self.settings.rules = before;
                        }
                    }
                    crate::displays::activate(&mut self.layout, &self.screens);
                    self.settings.boxes.extend(prev.removed);
                    self.settings.custom_fonts.extend(prev.fonts);
                    self.settings.recent = self
                        .layout
                        .groups
                        .iter()
                        .flat_map(|g| &g.tabs)
                        .any(|t| matches!(t.content, Content::Recent));
                    self.navigation.retain(&self.layout);
                    self.prune();
                    self.prepare_wall();
                    self.hover = None;
                    self.scroll.clear();
                    self.sync_catalog(false);
                    self.writer.save(&self.layout, &self.settings);
                    self.refresh_editor();
                }
                return self.paint(None);
            }
            Action::Location | Action::Forget | Action::Transfer(_) | Action::Cancel => {}
        }
        self.changed(old)?;
        if let Some(panel) = raise.and_then(|id| self.panels.get(&id)) {
            panel.raise();
        }
        Ok(())
    }
    pub(super) fn refresh_files(&mut self) {
        self.catalog.invalidate();
        self.sync_catalog(true);
    }
    pub(super) fn rename_tab(&mut self, id: u64, n: usize, title: String) {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 128 || title.chars().any(char::is_control) {
            return;
        }
        if let Some(t) = self.layout.group_mut(id).and_then(|g| g.tabs.get_mut(n)) {
            let old = std::mem::replace(&mut t.title, title.to_owned());
            if matches!(t.content, Content::Managed(_) | Content::Links(_)) {
                for entry in &mut self.settings.rules.entries {
                    if entry.target == old {
                        entry.target = title.to_owned();
                    }
                }
            }
        }
    }
    pub(super) fn detach_layout(&mut self, id: u64, only: Option<usize>) {
        if let Some(index) =
            only.filter(|_| self.layout.group(id).is_some_and(|g| g.tabs.len() > 1))
        {
            let g = self.layout.group(id).unwrap();
            for slot in index..g.tabs.len().saturating_sub(1) {
                self.navigation.swap(id, slot, slot + 1);
            }
            self.layout.remove_tab(id, index);
        } else {
            self.layout.remove_group(id);
        }
        self.categories.retain(|(k, _), _| *k != id);
        self.scroll.remove(&id);
    }
    pub(super) fn separate(&mut self, id: u64, index: usize, all: bool) -> Vec<u64> {
        let Some(source) = self.layout.group(id).cloned() else {
            return vec![];
        };
        let Some(moved) = self.layout.separate(id, index, all) else {
            return vec![];
        };
        self.navigation
            .remember(&source, self.scroll.get(&id).copied().unwrap_or_default());
        self.navigation.separate(&source, &moved);
        let (screen, _) = project(&self.screens, &source.rect, false);
        let positions = self.screens[screen].cascade(&source.rect, moved.len());
        for ((_, new_id), pos) in moved.iter().zip(positions) {
            self.layout.group_mut(*new_id).unwrap().rect = pos;
            if let Some(style) = self.settings.boxes.get(&id).copied() {
                self.settings.boxes.insert(*new_id, style);
            }
            if let Some(fonts) = self.settings.custom_fonts.get(&id).cloned() {
                self.settings.custom_fonts.insert(*new_id, fonts);
            }
        }
        for new_id in moved.iter().map(|m| m.1).chain([id]) {
            let group = self.layout.group(new_id).unwrap();
            self.scroll.insert(new_id, self.navigation.row(group));
        }
        self.categories.retain(|(k, _), _| *k != id);
        moved.into_iter().map(|(_, k)| k).collect()
    }
    pub(super) unsafe fn append_tab(&mut self, id: u64, tab: Tab) {
        if self.layout.add_tab(id, tab) {
            let g = self.layout.group_mut(id).unwrap();
            g.folded = false;
            g.rect.h = g.rect.h.max(156);
            self.scroll.remove(&id);
        } else {
            self.report("每个盒子最多可有 32 个标签。");
        }
    }
    pub(super) unsafe fn menu(&mut self, id: u64, hit: Hit, p: Point) -> Result<()> {
        if let Hit::Item(index) = hit {
            return self.file_menu(id, index, p);
        }
        let hit = match hit {
            Hit::Tab(i) => Hit::Tab(self.slot(id, i).tab),
            _ => hit,
        };
        let Some(g) = self.layout.group(id) else {
            return Ok(());
        };
        if self.isolated {
            println!("BOX_MENU id={id} hit={hit:?}");
            return Ok(());
        }
        let style = self.display_settings().style(id);
        let state = ui::MenuState {
            undo: !self.undo.is_empty(),
            locked: style.locked,
            title: style.show_title,
            dark: self.dark(),
            dpi: self.panels.get(&id).map_or(96, |w| w.dpi as u32),
        };
        if let Some(action) = ui::group_menu(self.hub, g, hit, p, state)? {
            self.action(id, hit, p, action)?
        }
        self.loaded();
        Ok(())
    }
}
