use super::*;
use crate::{ole::Keys, transfer::Action as DropAction};

impl Desk {
    unsafe fn capture(&mut self, id: u64, origin: Point, kind: DragKind) {
        let right = matches!(kind, DragKind::Item { right: true, .. });
        let pending_threshold = (!matches!(kind, DragKind::Tab { .. })).then(|| {
            use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
            let dpi = self.panels[&id].dpi as u32;
            Point::new(
                GetSystemMetricsForDpi(SM_CXDRAG, dpi).max(1),
                GetSystemMetricsForDpi(SM_CYDRAG, dpi).max(1),
            )
        });
        self.drag = Some(Drag {
            id,
            origin,
            pending_threshold,
            kind,
        });
        if !self.isolated {
            self.real_drag = button_down(!right);
            SetCapture(self.panels[&id].hwnd);
            self.timer(T_DRAG, 30);
        }
    }
    pub(super) unsafe fn begin_files(
        &mut self,
        id: u64,
        index: usize,
        p: Point,
        right: bool,
        cursor: Point,
    ) -> Result<()> {
        if self
            .layout
            .group(id)
            .is_some_and(|g| matches!(g.current().content, Content::Recent))
        {
            return Ok(());
        }
        let paths = self.selection_paths(id, index);
        if paths.is_empty() {
            return Ok(());
        }
        if self
            .files
            .overlaps(&activity::Scope::paths(paths.iter().map(PathBuf::as_path)))
        {
            self.report(shell::IN_USE);
            return Ok(());
        }
        let origins = match self.panels[&id].files().selection_origins(&paths) {
            Ok(ids) => ids,
            Err(e) => {
                self.report(&format!("无法核对拖放源。{e}"));
                return Ok(());
            }
        };
        self.capture(
            id,
            self.panels[&id].rect.to_screen(p),
            DragKind::Item {
                paths,
                right,
                origins,
            },
        );
        self.drag_move(cursor)
    }
    pub(super) unsafe fn clear_others(&self, id: u64) {
        for (&other, panel) in &self.panels {
            if other != id {
                panel.files().clear();
            }
        }
    }
    unsafe fn pointer(&mut self, id: u64, p: Point, hit: Hit) -> Result<()> {
        let panel = &self.panels[&id];
        panel.raise();
        self.clear_others(id);
        let rect = panel.rect;
        let dpi = panel.dpi;
        let screen = panel.screen;
        let origin = rect.to_screen(p);
        let Some(g) = self.layout.group(id) else {
            return Ok(());
        };
        let locked =
            self.display_settings().style(id).locked || !crate::displays::identified(&self.screens);
        if !matches!(hit, Hit::Item(_) | Hit::Prev | Hit::Next | Hit::Tab(_)) {
            panel.files().clear();
            if !self.isolated {
                let _ = SetFocus(Some(panel.hwnd));
            }
        }
        self.first_click = None;
        let kind = match hit {
            Hit::Folder => return self.set_hover(Some((id, hit)), true),
            Hit::Back => {
                return self.go(
                    id,
                    if !self.isolated && key(VK_CONTROL) {
                        Go::Root
                    } else {
                        Go::Back
                    },
                )
            }
            Hit::View => return self.action(id, hit, origin, Action::Compact),
            Hit::PreviewLegacy => {
                self.edit_settings(None)?;
                self.tell(crate::preferences::CommandToEditor::Migration);
                return Ok(());
            }
            Hit::KeepDesktop => {
                if !self.isolated
                    && ui::confirm(
                        self.hub,
                        "清除此标签的旧版引用？文件仍留在原处，自动整理会跳过这些桌面文件。",
                    )
                {
                    return self.keep_desktop(id);
                }
                return Ok(());
            }
            Hit::Retry => {
                self.refresh_files();
                return self.paint(Some(id));
            }
            Hit::ChangePath => return self.action(id, hit, origin, Action::ChangeFolder),
            Hit::Lock => return self.action(id, hit, origin, Action::Lock),
            Hit::Menu => return self.menu(id, hit, origin),
            Hit::Fold => return self.action(id, hit, origin, Action::Fold),
            Hit::Prev | Hit::Next => {
                let len = self.pages.get(&id).map_or(g.tabs.len(), |p| p.slots.len());
                let index = panel
                    .targets()
                    .grid
                    .as_ref()
                    .and_then(|grid| grid.adjacent_page(hit == Hit::Next, len))
                    .unwrap_or(g.active);
                return self.switch_tab(id, index);
            }
            Hit::Tab(i) => {
                let slot = self.slot(id, i);
                self.switch_tab(id, i)?;
                if slot.category.is_some() {
                    return Ok(());
                }
                DragKind::Tab {
                    index: slot.tab,
                    active: false,
                }
            }
            Hit::Title | Hit::Edge(_) if locked => return Ok(()),
            Hit::Title => DragKind::Move {
                original: g.rect.clone(),
                offset: Point::new(dip(p.x, dpi), dip(p.y, dpi)),
            },
            Hit::Edge(edge) => DragKind::Resize {
                original: g.rect.clone(),
                rect,
                screen,
                edge,
            },
            Hit::Item(index) => {
                self.first_click = self.path(id, index).map(|p| (id, p));
                return Ok(());
            }
            Hit::Blank => return self.paint(None),
        };
        self.capture(id, origin, kind);
        self.paint(Some(id))
    }
    pub(super) unsafe fn switch_tab(&mut self, id: u64, tab: usize) -> Result<()> {
        let slot = self.slot(id, tab);
        let Some(g) = self.layout.group_mut(id) else {
            return Ok(());
        };
        if slot.tab >= g.tabs.len() {
            return Ok(());
        }
        if g.active == slot.tab && self.categories.get(&(id, slot.tab)).copied() == slot.category {
            return Ok(());
        }
        self.navigation
            .remember(g, self.scroll.get(&id).copied().unwrap_or(0));
        g.active = slot.tab;
        self.categories.remove(&(id, slot.tab));
        self.pending_edit.remove(&id);
        if let Some(cat) = slot.category {
            self.categories.insert((id, slot.tab), cat);
        }
        self.hover = None;
        self.restore.remove(&id);
        self.scroll.insert(
            id,
            if slot.category.is_some() {
                0
            } else {
                self.navigation.row(g)
            },
        );
        self.sync_catalog(false);
        self.writer.save(&self.layout, &self.settings);
        if let Some(panel) = self.panels.get(&id) {
            panel.files().clear();
        }
        self.refresh_editor();
        self.paint(Some(id))
    }
    pub(super) unsafe fn over(&mut self, hit: Option<(u64, Hit)>) -> Result<()> {
        self.set_hover(hit, false)
    }
    unsafe fn set_hover(&mut self, hit: Option<(u64, Hit)>, folder_pressed: bool) -> Result<()> {
        if hit == self.hover && self.folder_pressed == folder_pressed {
            return Ok(());
        }
        self.folder_pressed = folder_pressed;
        let previous = self.hover;
        self.hover = hit;
        let title = |value: Option<(u64, Hit)>| value.filter(|(_, h)| h.is_title()).map(|v| v.0);
        if title(previous) != title(hit) {
            if let Some(id) = title(previous) {
                self.fade(id, false)
            }
            if let Some(id) = title(hit) {
                self.fade(id, true)
            }
        }
        if self.unfolded.is_some()
            || hit.is_some_and(|(id, _)| self.display_settings().style(id).auto_fold)
        {
            self.timer(T_FOLD, 350);
        }
        if let Some((id, _)) = previous {
            self.paint(Some(id))?;
        }
        if let Some((id, _)) = hit.filter(|v| Some(v.0) != previous.map(|x| x.0)) {
            self.paint(Some(id))?;
        }
        Ok(())
    }
    unsafe fn target(&self, pt: Point) -> (Option<Dest>, bool) {
        let under = WindowFromPoint(POINT { x: pt.x, y: pt.y });
        if let Some(id) = self.id_for(under) {
            let panel = &self.panels[&id];
            return (panel.targets().at(id, panel.rect.local(pt)), false);
        }
        let mut class = [0; 64];
        let len = GetClassNameW(under, &mut class);
        let class = String::from_utf16_lossy(&class[..len as usize]);
        let desktop = host::desktop().is_some_and(|r| r == under || IsChild(r, under).as_bool());
        (
            None,
            desktop
                && matches!(
                    class.as_str(),
                    "SysListView32" | "SHELLDLL_DefView" | "Progman" | "WorkerW"
                ),
        )
    }
    unsafe fn update_dwell(&mut self, target: Option<Dest>) {
        let pair = target.filter(|d| d.tab_bar).map(|d| (d.id, d.tab));
        if self.dwell.map(|(id, n, _)| (id, n)) != pair {
            self.dwell = pair.map(|(id, n)| (id, n, Instant::now()));
            if pair.is_some() {
                self.timer(T_TAB, 400)
            } else {
                self.stop(T_TAB)
            }
        }
    }
    pub(super) unsafe fn dwell_tab(&mut self) -> Result<()> {
        let Some((id, n, start)) = self.dwell else {
            return Ok(());
        };
        let target = self.preview.or_else(|| self.inbox.preview.get());
        if !target.is_some_and(|d| d.tab_bar && d.id == id && d.tab == n) {
            return Ok(());
        }
        let elapsed = start.elapsed().as_millis();
        if elapsed < 400 {
            self.timer(T_TAB, (400 - elapsed) as u32);
            return Ok(());
        }
        self.switch_tab(id, n)
    }
    pub(super) unsafe fn external_hover(&mut self) -> Result<()> {
        let preview = self.inbox.preview.get();
        self.update_dwell(preview);
        let hint = self.inbox.hint.borrow().clone();
        if let (Some(target), Some((path, keys, effect))) = (preview, hint) {
            self.hint(
                host::cursor(),
                Some(&path),
                Some(target),
                false,
                keys,
                Some(effect),
            )?;
            self.timer(T_DROP, 45);
        } else {
            self.drag_hint = None;
        }
        self.request_render();
        Ok(())
    }
    unsafe fn hint(
        &mut self,
        pt: Point,
        path: Option<&Path>,
        target: Option<Dest>,
        out: bool,
        keys: Keys,
        effect: Option<DropAction>,
    ) -> Result<()> {
        let Some(root) = self.root else { return Ok(()) };
        let caption = if let Some(d) = target {
            let Some(g) = self.layout.group(d.id) else {
                return Ok(());
            };
            let Some(t) = g.tabs.get(self.slot(d.id, d.tab).tab) else {
                return Ok(());
            };
            let sub = self.subfolder(d);
            let title = sub
                .as_ref()
                .and_then(|v| v.file_name())
                .map_or_else(|| t.title.clone(), |s| s.to_string_lossy().into_owned());
            let name = effect;
            if d.heading && keys.alt {
                "创建映射标签".into()
            } else if path.is_none() {
                format!("转移到 {title}")
            } else if keys.right {
                format!("选择操作 · {title}")
            } else if !keys.ctrl
                && !keys.alt
                && sub.is_none()
                && path.and_then(Path::parent) == self.directory(g.id, g.active).as_deref()
                && g.active == self.slot(d.id, d.tab).tab
            {
                if t.order.by == Sort::Manual && !t.order.dates {
                    "调整顺序".into()
                } else {
                    "当前为自动排列".into()
                }
            } else {
                format!(
                    "{} → {title}",
                    match name {
                        Some(DropAction::Copy) => "复制",
                        Some(DropAction::Move) => "移动",
                        Some(DropAction::Link) => "快捷方式",
                        _ => "无法放置",
                    }
                )
            }
        } else if path.is_none() {
            "拆成独立盒子".into()
        } else if out {
            match keys.action(DropAction::Move) {
                Some(DropAction::Link) => "桌面快捷方式",
                Some(DropAction::Copy) => "复制到桌面",
                _ => "移回桌面",
            }
            .into()
        } else {
            "无法放置".into()
        };
        let i = nearest(&self.screens, pt);
        let screen = &self.screens[i];
        let dpi = screen.dpi;
        if self.drag_hint.is_none() {
            self.drag_hint = Some((Panel::hint(root)?, String::new()));
        }
        let (panel, last) = self.drag_hint.as_mut().unwrap();
        let redraw = *last != caption || panel.dpi != dpi;
        if redraw {
            let icon = path.and_then(|p| self.catalog.icon(p, scale(48, dpi)));
            let image = icon.map(|bitmap| Image::from_pixels(bitmap)).transpose()?;
            *panel.surface() = Some(view::drag_hint(image.as_ref(), &caption, dpi)?);
            *last = caption;
        }
        let mut frame = panel.rect;
        if let Some(image) = panel.surface().as_ref() {
            frame.w = image.w;
            frame.h = image.h;
        }
        let offset = |p: i32, d: i32, max: i32| {
            let gap = scale(15, dpi);
            if p + d + gap > max {
                p - gap - d
            } else {
                p + gap
            }
        };
        frame.x = offset(pt.x, frame.w, screen.area.right());
        frame.y = offset(pt.y, frame.h, screen.area.bottom());
        if redraw || panel.rect != frame {
            panel.present(root, i, frame, dpi)?;
        }
        Ok(())
    }

    unsafe fn panel_at(&self, pt: Point, except: u64, header: bool) -> Option<u64> {
        let root = self.root?;
        let mut next = None;
        for _ in 0..self.panels.len() + 16 {
            let h = FindWindowExW(Some(root), next, host::CARD, None).ok()?;
            next = Some(h);
            let Some((&id, panel)) = self.panels.iter().find(|(_, p)| p.hwnd == h) else {
                continue;
            };
            if id == except || !panel.contains(pt) {
                continue;
            }
            if header
                && (self.display_settings().style(id).locked
                    || !panel
                        .targets()
                        .grid
                        .as_ref()
                        .and_then(|grid| grid.header)
                        .is_some_and(|bar| bar.has(panel.rect.local(pt))))
            {
                return None;
            }
            return Some(id);
        }
        None
    }
    pub(super) unsafe fn drag_move(&mut self, pt: Point) -> Result<()> {
        let Some(id) = self.drag.as_ref().map(|d| d.id) else {
            return Ok(());
        };
        let style = self.display_settings().style(id);
        let drag = self.drag.as_mut().unwrap();
        let delta = Point::new(pt.x - drag.origin.x, pt.y - drag.origin.y);
        if let Some(threshold) = drag.pending_threshold {
            if delta.x.abs() < threshold.x && delta.y.abs() < threshold.y {
                return Ok(());
            }
            // A native begin-drag notification alone must not consume the first click.
            drag.pending_threshold = None;
            self.first_click = None;
        }
        let Some(group) = self.layout.group(id) else {
            return Ok(());
        };
        let (i, proposal, edge) = match &mut drag.kind {
            DragKind::Move { original, offset } => {
                let i = nearest(&self.screens, pt);
                (
                    i,
                    self.screens[i].dragged(original, *offset, pt, group.folded),
                    None,
                )
            }
            DragKind::Resize {
                rect, screen, edge, ..
            } => {
                let size = self.screens[*screen].resize(*rect, *edge, delta, group, style);
                (*screen, size, Some(*edge))
            }
            DragKind::Tab { active, .. } => {
                if !*active && delta.x.abs().max(delta.y.abs()) < scale(5, self.panels[&id].dpi) {
                    return Ok(());
                }
                *active = true;
                let dest = self.panel_at(pt, 0, false).and_then(|k| {
                    let panel = &self.panels[&k];
                    panel.targets().at(k, panel.rect.local(pt))
                });
                if self.preview != dest {
                    self.preview = dest;
                    self.paint(None)?;
                }
                if !style.locked {
                    self.hint(
                        pt,
                        None,
                        dest,
                        false,
                        Keys::internal(false, false, false, false),
                        None,
                    )?;
                }
                return Ok(());
            }
            DragKind::Item { paths, right, .. } => {
                let first = paths.first().cloned();
                let right = *right;
                let (target, out) = self.target(pt);
                let under = WindowFromPoint(POINT { x: pt.x, y: pt.y });
                if !self.lab
                    && target.is_none()
                    && !out
                    && self.id_for(under).is_none()
                    && !under.is_invalid()
                {
                    if let Some(Drag {
                        kind: DragKind::Item { paths, origins, .. },
                        ..
                    }) = self.end_capture()
                    {
                        let scope = activity::Scope::paths(paths.iter().map(PathBuf::as_path));
                        if self.files.overlaps(&scope) {
                            self.report(shell::IN_USE);
                        } else if let Err(e) = origins.verify(&paths) {
                            self.report(&format!("拖动期间文件已更换。{e}"));
                        } else {
                            match crate::ole::drag_out(&paths, right) {
                                Ok(flight) => self.files.shell.track(scope, flight),
                                Err(e) => self.report(&format!("无法开始系统拖放。{e}")),
                            }
                        }
                        self.sync_catalog(true);
                    }
                    return self.paint(None);
                }
                self.update_dwell(target);
                let keys = Keys::internal(key(VK_CONTROL), key(VK_SHIFT), key(VK_MENU), right);
                let effect = target.and_then(|d| {
                    let DragKind::Item { paths, .. } = &self.drag.as_ref()?.kind else {
                        return None;
                    };
                    self.panels.get(&d.id)?.targets().action(d, paths, keys)
                });
                self.hint(pt, first.as_deref(), target, out, keys, effect)?;
                if self.preview != target {
                    self.preview = target;
                    self.paint(None)?;
                }
                SetCursor(
                    LoadCursorW(
                        None,
                        if target.is_some() || out {
                            IDC_ARROW
                        } else {
                            IDC_NO
                        },
                    )
                    .ok(),
                );
                return Ok(());
            }
        };
        let candidate = if edge.is_none()
            && delta.x.abs().max(delta.y.abs()) > scale(4, self.panels[&id].dpi)
        {
            self.panel_at(pt, id, true)
        } else {
            None
        };
        if self.merge.map(|v| v.0) != candidate {
            self.merge = candidate.map(|k| (k, Instant::now()));
        }
        let screen = &self.screens[i];
        let rect = self.assist.adjust(
            screen,
            proposal,
            group,
            &self.layout.groups,
            edge,
            style,
            self.settings.snap,
            !self.isolated && key(VK_CONTROL),
            !self.isolated && key(VK_SHIFT),
        );
        if let Some(root) = self.root {
            if let Some((key, _)) = self
                .merge
                .filter(|(_, start)| start.elapsed().as_millis() >= 400)
            {
                let to = &self.panels[&key];
                self.assist.merge(root, &self.screens[to.screen], to.rect);
            } else {
                self.assist
                    .show(root, screen, screen.frame(&rect, group.folded));
            }
        }
        if rect == group.rect {
            return Ok(());
        }
        self.layout.group_mut(id).unwrap().rect = rect;
        self.paint(Some(id))
    }
    unsafe fn end_capture(&mut self) -> Option<Drag> {
        self.assist.clear();
        self.merge = None;
        self.dwell = None;
        self.drag_hint = None;
        self.stop(T_TAB);
        self.stop(T_DRAG);
        self.preview = None;
        let drag = self.drag.take()?;
        if self.unfolded.is_some() {
            self.timer(T_FOLD, 350);
        }
        if self
            .panels
            .get(&drag.id)
            .is_some_and(|p| p.hwnd == GetCapture())
        {
            let _ = ReleaseCapture();
        }
        Some(drag)
    }
    pub(super) unsafe fn cancel(&mut self) {
        self.folder_pressed = false;
        if let Some(drag) = self.end_capture() {
            if let DragKind::Move { original, .. } | DragKind::Resize { original, .. } = drag.kind {
                if let Some(g) = self.layout.group_mut(drag.id) {
                    if g.rect != original {
                        g.rect = original;
                        self.writer.save(&self.layout, &self.settings);
                    }
                }
            }
            self.hover = None;
        }
    }
    unsafe fn transfer_tabs(&mut self, from: u64, index: Option<usize>, to: u64, at: usize) {
        if self.display_settings().style(from).locked || self.display_settings().style(to).locked {
            return;
        }
        let src = self.layout.group(from).unwrap();
        let dst = self.layout.group(to).unwrap();
        self.navigation
            .remember(src, self.scroll.get(&from).copied().unwrap_or(0));
        self.navigation
            .remember(dst, self.scroll.get(&to).copied().unwrap_or(0));
        let count = if index.is_some() { 1 } else { src.tabs.len() };
        if self.layout.transfer(from, index, to, at) {
            self.navigation.transfer(from, index, to, at, count);
            self.categories
                .retain(|(id, _), _| *id != from && *id != to);
            self.layout.group_mut(to).unwrap().folded = false;
            for k in [from, to] {
                if let Some(g) = self.layout.group(k) {
                    self.scroll.insert(k, self.navigation.row(g));
                }
            }
            if let Some(p) = self.panels.get(&to) {
                p.raise();
            }
        } else {
            self.report("目标盒子无法容纳更多标签。");
        }
    }
    pub(super) unsafe fn finish_drag(&mut self, pt: Point, flags: usize) -> Result<()> {
        let merge = self.merge.filter(|(id, start)| {
            start.elapsed().as_millis() >= 400
                && self.panels.get(id).is_some_and(|p| {
                    p.targets()
                        .grid
                        .as_ref()
                        .and_then(|g| g.header)
                        .is_some_and(|bar| bar.has(p.rect.local(pt)))
                })
        });
        let Some(drag) = self.end_capture() else {
            return Ok(());
        };
        if drag.pending_threshold.is_some() {
            return Ok(());
        }
        let id = drag.id;
        let mut old = self.layout.clone();
        match drag.kind {
            DragKind::Move { original, .. } | DragKind::Resize { original, .. } => {
                if let Some(g) = old.group_mut(id) {
                    g.rect = original;
                }
                if let Some((to, _)) = merge {
                    let at = self.layout.group(to).unwrap().tabs.len();
                    self.transfer_tabs(id, None, to, at);
                }
            }
            DragKind::Item {
                paths,
                right,
                origins,
            } => {
                let (dest, out) = self.target(pt);
                if dest.is_some() || out {
                    self.place(
                        dest,
                        paths,
                        Keys::internal(
                            flags & 8 != 0,
                            flags & 4 != 0,
                            GetKeyState(VK_MENU.0 as _) < 0,
                            right,
                        ),
                        origins,
                    )?;
                }
                return self.paint(None);
            }
            DragKind::Tab {
                index,
                active: true,
            } => {
                if let Some(to) = self.panel_at(pt, 0, false) {
                    let destination = match self.hit(to, self.panels[&to].rect.local(pt)) {
                        Hit::Tab(n) => Some(self.slot(to, n).tab),
                        _ => None,
                    };
                    if to == id {
                        if let Some(end) = destination.filter(|end| *end != index) {
                            let g = self.layout.group_mut(id).unwrap();
                            let tab = g.tabs.remove(index);
                            g.tabs.insert(end, tab);
                            g.active = end;
                            let range = index.min(end)..index.max(end);
                            if index < end {
                                for i in range {
                                    self.navigation.swap(id, i, i + 1)
                                }
                            } else {
                                for i in range.rev() {
                                    self.navigation.swap(id, i, i + 1)
                                }
                            }
                            self.categories.retain(|(k, _), _| *k != id);
                        }
                    } else {
                        let at = destination
                            .unwrap_or_else(|| self.layout.group(to).unwrap().tabs.len());
                        self.transfer_tabs(id, Some(index), to, at);
                    }
                } else if !self.display_settings().style(id).locked {
                    if let Some(&new_id) = self.separate(id, index, false).first() {
                        let s = &self.screens[nearest(&self.screens, pt)];
                        let g = self.layout.group_mut(new_id).unwrap();
                        g.rect = s.dragged(&g.rect, Point::new(90, 15), pt, false);
                    }
                }
            }
            _ => return Ok(()),
        }
        self.changed(old)
    }
    pub(super) unsafe fn wheel(&mut self, id: u64, p: Point, delta: i16, ctrl: bool) -> Result<()> {
        let Some(page) = self.pages.get(&id) else {
            return Ok(());
        };
        let len = page.slots.len();
        let tabs = !ctrl
            && len > 1
            && self.panels[&id]
                .targets()
                .grid
                .as_ref()
                .and_then(|g| g.strip)
                .is_some_and(|r| r.has(p));
        let amount = self
            .wheel_delta
            .filter(|a| a.0 == id && a.1 == tabs)
            .map_or(0, |a| a.2)
            + i32::from(delta);
        self.wheel_delta = Some((id, tabs, amount % 120));
        let steps = amount / 120;
        if steps == 0 {
            return Ok(());
        }
        if ctrl {
            let next = (self.settings.style(id).icon_size + steps * 4).clamp(32, 80);
            self.settings.boxes.entry(id).or_default().icon_size = Some(next);
            self.writer.save(&self.layout, &self.settings);
            self.refresh_editor();
            return self.paint(Some(id));
        }
        if tabs {
            return self.switch_tab(
                id,
                (page.group.active as i32 - steps).rem_euclid(len as i32) as usize,
            );
        }
        self.panels[&id].files().wheel(steps);
        Ok(())
    }
    pub(super) unsafe fn input(&mut self, id: u64, msg: &MSG) -> Result<bool> {
        if matches!(
            msg.message,
            WM_LBUTTONDOWN
                | WM_RBUTTONDOWN
                | WM_XBUTTONDOWN
                | WM_KEYDOWN
                | WM_SYSKEYDOWN
                | WM_MOUSEWHEEL
        ) {
            self.input_epoch = self.input_epoch.wrapping_add(1);
            // A new user action takes precedence over delayed folder editing,
            // including the interval between creation and the catalog refresh.
            for (id, path) in self.pending_edit.drain() {
                if self.restore.get(&id) == Some(&path) {
                    self.restore.remove(&id);
                }
            }
        }
        let loc = Point::new(
            msg.lParam.0 as i16 as i32,
            (msg.lParam.0 >> 16) as i16 as i32,
        );
        let panel = &self.panels[&id];
        if msg.hwnd == panel.files().hwnd() {
            return self.list_input(id, msg, loc);
        }
        let pt = panel.rect.to_screen(loc);
        let point = if msg.message == WM_MOUSEWHEEL {
            panel.rect.local(loc)
        } else {
            loc
        };
        if self.drag.is_none()
            && self
                .layout
                .group(id)
                .is_some_and(|g| matches!(g.current().content, Content::Notes(_)))
        {
            let owns = msg.message == WM_KEYDOWN
                || GetCapture() == panel.hwnd
                || panel
                    .targets()
                    .grid
                    .as_ref()
                    .is_some_and(|grid| !grid.folded && grid.area.has(point));
            if owns {
                self.notes.set_dark(self.dark());
                let group = self.layout.group_mut(id).unwrap();
                if let Content::Notes(notes) = &mut group.tabs[group.active].content {
                    let before = notes.clone();
                    if self.notes.input(id, panel.hwnd, notes, msg, point) {
                        if before != *notes {
                            self.writer.save(&self.layout, &self.settings);
                            self.refresh_schedule();
                        }
                        self.paint(Some(id))?;
                        return Ok(true);
                    }
                }
            }
        }

        let hit = self.hit(id, loc);
        if !self.isolated
            && self.drag.is_none()
            && self.hover.is_none_or(|v| v.0 != id)
            && (msg.message == WM_MOUSEMOVE
                || (msg.message == WM_LBUTTONDOWN && hit == Hit::Folder))
        {
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as _,
                dwFlags: TME_LEAVE,
                hwndTrack: msg.hwnd,
                ..Default::default()
            };
            let _ = TrackMouseEvent(&mut track);
        }
        match msg.message {
            WM_XBUTTONUP => self.go(
                id,
                if msg.wParam.0 >> 16 == 1 {
                    Go::Back
                } else {
                    Go::Forward
                },
            )?,
            WM_LBUTTONDOWN => self.pointer(id, loc, hit)?,
            WM_LBUTTONUP if self.folder_pressed => self.over(Some((id, hit)))?,
            WM_LBUTTONUP => self.finish_drag(pt, msg.wParam.0)?,
            WM_LBUTTONDBLCLK => match hit {
                Hit::Folder => self.action(id, hit, pt, Action::Folder)?,
                Hit::Title | Hit::Fold => self.action(id, hit, pt, Action::Fold)?,
                Hit::Tab(i) => {
                    self.action(id, Hit::Tab(self.slot(id, i).tab), pt, Action::Rename)?
                }
                Hit::Item(i) => {
                    if let Some((first_id, path)) = self.first_click.take() {
                        if first_id == id && self.path(id, i).as_ref() == Some(&path) {
                            self.activate_file(id, i)?;
                        }
                    }
                }
                Hit::Blank => self.go(id, Go::Back)?,
                _ => {}
            },
            WM_RBUTTONUP
                if self
                    .drag
                    .as_ref()
                    .is_some_and(|d| matches!(d.kind, DragKind::Item { right: true, .. })) =>
            {
                self.finish_drag(pt, msg.wParam.0)?
            }
            WM_RBUTTONUP => {
                if self.drag.is_some() {
                    self.cancel();
                    self.paint(None)?
                } else {
                    self.menu(id, hit, pt)?
                }
            }
            WM_SYSKEYDOWN | WM_KEYDOWN if self.file_keys(id, msg)? => {}
            WM_MOUSEWHEEL if self.drag.is_some() => {}
            WM_MOUSEWHEEL => self.wheel(
                id,
                point,
                (msg.wParam.0 >> 16) as i16,
                msg.wParam.0 & 8 != 0,
            )?,
            WM_MOUSEMOVE if self.drag.is_some() => self.drag_move(pt)?,
            WM_MOUSEMOVE => {
                // Moving in with a held button must not start a folder press.
                let pressed = self.folder_pressed
                    && hit == Hit::Folder
                    && self.hover == Some((id, hit))
                    && msg.wParam.0 & 1 != 0;
                self.set_hover(Some((id, hit)), pressed)?
            }
            0x2a3
                if self.drag.is_none()
                    && (self.hover.is_some_and(|v| v.0 == id) || self.unfolded == Some(id)) =>
            {
                self.timer(T_FOLD, 220);
                self.over(None)?
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
