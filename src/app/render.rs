use super::*;
use crate::preferences::ThemeChoice;

pub(super) struct Fade {
    start: Instant,
    from: u8,
    to: u8,
}
impl Fade {
    pub(super) fn now(&self) -> u8 {
        let t = (self.start.elapsed().as_millis().min(120)) as i32;
        (self.from as i32 + (self.to as i32 - self.from as i32) * t / 120) as _
    }
}
pub(super) struct Fold {
    start: Instant,
    from: i32,
    to: i32,
}
impl Fold {
    fn now(&self) -> i32 {
        let t = (self.start.elapsed().as_secs_f64() / 0.16).min(1.0);
        self.from + ((self.to - self.from) as f64 * (1.0 - (1.0 - t).powi(3))).round() as i32
    }
}

impl Desk {
    pub(super) fn dark(&self) -> bool {
        match self.display_settings().theme {
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
            ThemeChoice::System => system::dark(),
        }
    }
    fn animations(&self) -> bool {
        self.display_settings().animations && !self.reduced_motion && !self.isolated
    }
    pub(super) unsafe fn fade(&mut self, id: u64, show: bool) {
        if !self.animations() {
            self.fades.remove(&id);
            return;
        }
        let from = self
            .fades
            .get(&id)
            .map_or(if show { 0 } else { 255 }, Fade::now);
        let to = if show { 255 } else { 0 };
        self.fades.insert(
            id,
            Fade {
                start: Instant::now(),
                from,
                to,
            },
        );
        self.timer(T_ANIMATE, 16);
    }
    pub(super) unsafe fn fold_to(&mut self, id: u64, folded: bool) {
        if !self.animations() {
            self.folds.remove(&id);
            return;
        }
        if let (Some(panel), Some(group)) = (self.panels.get(&id), self.layout.group(id)) {
            let to = project(&self.screens, &group.rect, folded).1.h;
            if to != panel.rect.h {
                self.folds.insert(
                    id,
                    Fold {
                        start: Instant::now(),
                        from: panel.rect.h,
                        to,
                    },
                );
                self.timer(T_ANIMATE, 16);
            }
        }
    }
    pub(super) unsafe fn animate(&mut self) -> Result<()> {
        let dirty: HashSet<_> = self
            .fades
            .keys()
            .chain(self.folds.keys())
            .copied()
            .collect();
        self.fades.retain(|_, fade| fade.now() != fade.to);
        self.folds.retain(|_, fold| fold.now() != fold.to);
        for id in dirty {
            self.paint(Some(id))?;
        }
        if !self.fades.is_empty() || !self.folds.is_empty() {
            self.timer(T_ANIMATE, 16);
        }
        Ok(())
    }
    pub(super) fn directory(&self, id: u64, index: usize) -> Option<PathBuf> {
        let g = self.layout.group(id)?;
        let root = g.tabs.get(index)?.root()?;
        Some(self.navigation.current(g, index, root).to_owned())
    }
    pub(super) fn invalidate_pages(&mut self) {
        self.pages.retain(|id, _| self.layout.group(*id).is_some());
        for p in self.pages.values_mut() {
            p.revision = u64::MAX;
        }
    }
    pub(super) unsafe fn scroll_paint(&mut self, id: u64) -> Result<()> {
        self.sync_visible_files(id, &mut HashSet::new())
    }
    unsafe fn sync_visible_files(
        &mut self,
        id: u64,
        visible: &mut HashSet<(PathBuf, i32)>,
    ) -> Result<()> {
        let Some(panel) = self.panels.get(&id) else {
            return Ok(());
        };
        let Some(page) = self.pages.get(&id) else {
            return self.paint(Some(id));
        };
        let Some(grid) = panel.targets().grid.clone() else {
            return Ok(());
        };
        let style = self.display_settings().style(id);
        let files = panel.files();
        files.sync(
            &grid,
            &page.group,
            style,
            &mut self.catalog,
            visible,
            self.scroll.get(&id).copied().unwrap_or(0),
        )?;
        Ok(())
    }
    // Icon workers finish in batches during scrolling. The existing file views
    // can consume their results without rebuilding the wallpaper or title bars.
    pub(super) unsafe fn refresh_icons(&mut self) -> Result<()> {
        if self.root.is_none()
            || self.above.is_some()
            || self.drag.is_some()
            || (self.lab && !self.settled)
            || self.panels.len() != self.layout.groups.len()
            || self.layout.groups.iter().any(|g| {
                !self.panels.get(&g.id).is_some_and(Panel::live)
                    || self.pages.get(&g.id).is_none_or(|p| p.revision == u64::MAX)
            })
        {
            return self.paint(None);
        }
        if !self.lab && system::fullscreen() {
            self.timer(T_FULLSCREEN, 1500);
            return Ok(());
        }
        let mut visible = HashSet::new();
        for i in 0..self.layout.groups.len() {
            self.sync_visible_files(self.layout.groups[i].id, &mut visible)?;
        }
        self.catalog.retain_visible_requests(&visible);
        self.catalog.trim(&visible);
        Ok(())
    }
    pub(super) fn sync_catalog(&mut self, force: bool) {
        self.invalidate_pages();
        let shortcuts = self.display_settings().rules.folder_shortcuts;
        let recent = self.settings.recent;
        self.catalog.recent = if !recent {
            None
        } else if self.lab {
            Some(self.dir.join("recent"))
        } else {
            unsafe { config::known(&windows::Win32::UI::Shell::FOLDERID_Recent) }
        };
        let mut visible: HashSet<_> = self
            .layout
            .groups
            .iter()
            .filter(|g| !g.folded || self.display_settings().style(g.id).auto_fold)
            .filter_map(|g| match g.current().content {
                Content::Recent => self.catalog.recent.clone(),
                _ => self.directory(g.id, g.active),
            })
            .collect();
        // Management tracks the mapped root even when the desktop shows a
        // subdirectory or the box is folded. Reuse the catalog's async scans.
        if self.editor.is_some() {
            visible.extend(
                self.layout
                    .groups
                    .iter()
                    .filter_map(|g| g.current().root().map(Path::to_owned)),
            );
        }
        self.catalog.desktop = self
            .files
            .desktop
            .iter()
            .filter(|_| self.settings.rules.realtime)
            .cloned()
            .collect();
        self.catalog.sync(visible, shortcuts, force);
    }
    pub(super) unsafe fn go(&mut self, id: u64, go: Go) -> Result<()> {
        let Some(g) = self.layout.group(id) else {
            return Ok(());
        };
        let Some(root) = g.current().root() else {
            return Ok(());
        };
        let previous = self.navigation.current(g, g.active, root).to_owned();
        let back = matches!(go, Go::Back | Go::Root);
        let pos = self.scroll.get(&id).copied().unwrap_or(0);
        let Some(scroll) = self.navigation.visit(g, go, pos) else {
            return Ok(());
        };
        self.restore.remove(&id);
        if back {
            let parent = self.navigation.current(g, g.active, root);
            if let Some(name) = previous
                .strip_prefix(parent)
                .ok()
                .and_then(|p| p.iter().next())
            {
                self.restore.insert(id, parent.join(name));
            }
        }
        self.scroll.insert(id, scroll);
        self.first_click = None;
        self.hover = None;
        self.sync_catalog(false);
        self.paint(None)
    }
    pub(super) unsafe fn paint(&mut self, only: Option<u64>) -> Result<()> {
        if self.quiet.is_some() {
            return Ok(());
        }
        if self.above.is_some() && (self.layout.groups.is_empty() || !self.hotkey) {
            return self.toggle_above();
        }
        let Some(root) = self.root else { return Ok(()) };
        if only.is_none() {
            self.panels.retain(|id, _| self.layout.group(*id).is_some());
        }
        if !self.lab
            && self.above.is_none()
            && self.drag.is_none()
            && !self.panels.is_empty()
            && self.panels.len() == self.layout.groups.len()
            && self
                .panels
                .values()
                .all(|p| p.rect.w > 0 && p.screen < self.screens.len())
            && system::fullscreen()
        {
            self.timer(T_FULLSCREEN, 1500);
            return Ok(());
        }
        let settings = self
            .editor
            .as_ref()
            .and_then(|s| s.preview.as_ref())
            .unwrap_or(&self.settings);
        let mut visible = HashSet::new();
        let mut offline = false;
        let mut edits = Vec::new();
        for source in &self.layout.groups {
            let id = source.id;
            if only.is_some_and(|k| k != id) {
                continue;
            }
            let tab = source.current();
            let style = settings.style(id);
            let fonts = settings.fonts(id);
            let animations = settings.animations && !self.reduced_motion;
            let dir = match &tab.content {
                Content::Recent => self.catalog.recent.as_deref(),
                _ => tab
                    .root()
                    .map(|p| self.navigation.current(source, source.active, p)),
            };
            let list = dir.and_then(|p| self.catalog.lists.get(p));
            let revision = list.map_or(0, |l| l.revision);
            let rebuilt = self.pages.get(&id).is_none_or(|p| p.revision != revision)
                || !self.panels.contains_key(&id);
            if rebuilt {
                let page = pages::build(pages::Input {
                    group: source,
                    dir,
                    list,
                    style,
                    rules: &settings.rules,
                    show_hidden: settings.show_hidden,
                    category: self.categories.get(&(id, source.active)).copied(),
                });
                self.pages.insert(id, page);
            }
            let page = self.pages.get_mut(&id).unwrap();
            let count = page.paths().len();
            let children = rebuilt.then(|| {
                if !matches!(tab.content, Content::Folder(_)) {
                    return HashMap::new();
                }
                let folders = list
                    .into_iter()
                    .flat_map(|l| &l.entries)
                    .filter(|e| e.folder)
                    .map(|r| &r.path)
                    .collect::<HashSet<_>>();
                page.paths()
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| folders.contains(p))
                    .map(|(index, p)| (index, p.clone()))
                    .collect()
            });
            let group = &mut page.group;
            group.rect.clone_from(&source.rect);
            group.folded = if style.auto_fold {
                self.unfolded != Some(id)
            } else {
                source.folded
            };
            let (i, mut frame) = project(&self.screens, &group.rect, group.folded);
            let screen = &self.screens[i];
            if let Some(fold) = self.folds.get(&id) {
                frame.h = fold.now();
                group.folded = frame.h <= scale(30, screen.dpi);
            }
            let panel = match self.panels.entry(id) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(Panel::create(root, id, self.inbox.clone())?)
                }
                std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
            };
            if !panel.live() {
                host::signal(host::REBIND);
                continue;
            }
            let hovered = self.hover.is_some_and(|v| v.0 == id);
            let hover = self.hover.filter(|v| v.0 == id).map_or(Hit::Blank, |v| v.1);
            let buttons = self
                .fades
                .get(&id)
                .map_or(if hover.is_title() { 255 } else { 0 }, Fade::now);
            let target = self.preview.or_else(|| self.inbox.preview.get());
            let state = Interaction {
                hover,
                folder_pressed: self.folder_pressed && hover == Hit::Folder,
                target,
                buttons,
            };
            let wallpaper = if style.blur {
                self.walls.get(&screen.name)
            } else {
                self.sharp
                    .get(&screen.name)
                    .or_else(|| self.walls.get(&screen.name))
            };
            let legacy_label;
            let notice = if count != 0 || group.folded {
                None
            } else if list.is_some_and(|l| l.failed) {
                offline = true;
                Some(view::Notice::Unavailable("文件夹暂时不可用"))
            } else if list.is_some_and(|l| l.loading) {
                Some(view::Notice::Message("正在读取…"))
            } else {
                match &tab.content {
                    Content::Notes(_) => None,
                    Content::Links(items) if !items.is_empty() => {
                        legacy_label = format!("{} 个旧版引用，文件仍在原处", items.len());
                        Some(view::Notice::Legacy(&legacy_label))
                    }
                    Content::Links(_) => Some(view::Notice::Message("拖入文件开始收纳")),
                    Content::Recent => Some(view::Notice::Message("暂无最近使用记录")),
                    _ => Some(view::Notice::Message("此文件夹为空")),
                }
            };
            panel.set_radius(style.radius);
            panel.set_alpha(view::window_alpha(wallpaper, style, hovered))?;
            let scene = Scene {
                style,
                nested: tab.root().is_some() && dir != tab.root(),
                frame,
                screen,
                wallpaper,
                picture: self.pictures.get(&fonts.background, self.hub, host::WALL),
                group,
                tabs: &page.titles,
                state,
                fonts: &fonts,
                count,
                notice,
                mapped: matches!(tab.content, Content::Folder(_)),
            };
            let grid = {
                let mut surface = panel.surface();
                if surface
                    .as_ref()
                    .is_none_or(|v| v.w != frame.w || v.h != frame.h)
                {
                    *surface = Some(Image::new(frame.w, frame.h)?);
                }
                let image = surface.as_mut().unwrap();
                let grid = view::render(image, scene);
                if !group.folded {
                    if let Content::Notes(notes) = &tab.content {
                        self.notes.paint(id, image, &grid, notes, style, &fonts);
                    }
                }
                if self.flash == Some(id) {
                    image.fill(
                        R::new(0, 0, frame.w, frame.h),
                        scale(style.radius, screen.dpi),
                        0x8be6cd,
                        60,
                    );
                }
                grid
            };
            let loading = list.is_some_and(|l| l.loading);
            let files = panel.files();
            files.configure(&fonts.label, settings.renderer, animations);
            files.set_sections(&page.sections);
            files.set_read_only(matches!(tab.content, Content::Recent));
            if rebuilt {
                files.page_changed();
                files.set_cut(&self.cut);
            }
            files.sync(
                &grid,
                group,
                style,
                &mut self.catalog,
                &mut visible,
                self.scroll.get(&id).copied().unwrap_or(0),
            )?;
            if !loading && !group.folded {
                if let Some(path) = self.restore.remove(&id) {
                    let pending = self.pending_edit.remove(&id);
                    if files.restore_file(&path) && pending.as_ref() == Some(&path) {
                        if let Some(index) = files.focused() {
                            edits.push((id, index));
                        }
                    }
                }
            }
            let active = group.active;
            panel.set_targets(
                source,
                &page.slots,
                active,
                &self.navigation,
                grid,
                children,
            );
            panel.present(root, i, frame, screen.dpi)?;
        }
        if only.is_none() {
            self.catalog.trim(&visible);
            self.pictures.trim();
        }
        for (id, index) in edits {
            self.start_edit(id, index)?;
        }
        if let Some(above) = &self.above {
            above.sync()?;
        }
        if offline || (self.editor.is_some() && self.catalog.lists.values().any(|l| l.failed)) {
            self.timer(T_OFFLINE, 6000);
        }
        if self.lab
            && !self.settled
            && self.walls.len() == self.screens.len()
            && self.catalog.idle()
        {
            self.settled = true;
            let _ = GdiFlush();
            println!(
                "SETTLED elapsed_us={} icons={} folders={}",
                self.start.elapsed().as_micros(),
                self.catalog.icon_count(),
                self.catalog.lists.len()
            );
        }
        Ok(())
    }
}
