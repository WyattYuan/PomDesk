//! Route control notifications back through the main loop. Never enter Shell COM from WM_NOTIFY.
use super::*;
use crate::{
    file_menu::{self, Outcome},
    native::{self, Event},
};

fn remove_references(layout: &mut Layout, missing: &HashSet<String>) -> bool {
    let keep = |path: &PathBuf| lexical_path_key(path).is_none_or(|key| !missing.contains(&key));
    let mut changed = false;
    for tab in layout.groups.iter_mut().flat_map(|g| &mut g.tabs) {
        if let Content::Links(items) = &mut tab.content {
            let before = items.len();
            items.retain(keep);
            changed |= items.len() != before;
        }
        let order = &mut tab.order;
        let before = order.manual.len() + order.opens.len();
        order.manual.retain(keep);
        order.opens.retain(|path, _| keep(path));
        changed |= order.manual.len() + order.opens.len() != before;
    }
    changed
}

impl Desk {
    fn recent_page(&self, id: u64) -> bool {
        self.layout
            .group(id)
            .is_some_and(|g| matches!(g.current().content, Content::Recent))
    }

    fn invalidate_page(&mut self, id: u64) {
        if let Some(page) = self.pages.get_mut(&id) {
            page.revision = u64::MAX;
        }
    }

    pub(super) unsafe fn selection_paths(&self, id: u64, index: usize) -> Vec<PathBuf> {
        let list = self.panels[&id].files();
        let indices = list.selected();
        if !indices.contains(&index) {
            return self.path(id, index).into_iter().collect();
        }
        list.paths_at(&indices)
    }
    unsafe fn confirm_selection(&self, id: u64, paths: &[PathBuf]) -> bool {
        match self.panels[&id].files().verify_selection(paths) {
            Ok(()) => true,
            Err(e) => {
                self.report(&e.to_string());
                false
            }
        }
    }
    unsafe fn confirm_edit(&self, id: u64, proof: &native::Edit) -> bool {
        if let Err(e) = proof.verify() {
            self.panels[&id].files().clear();
            self.report(&e.to_string());
            return false;
        }
        true
    }
    fn removed_items(&mut self, paths: &[PathBuf]) -> bool {
        // Shell operations can be cancelled partway through a selection.
        let missing: HashSet<_> = paths
            .iter()
            .filter(|path| {
                std::fs::symlink_metadata(path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            })
            .filter_map(|path| lexical_path_key(path))
            .collect();
        if missing.is_empty() {
            return false;
        }
        if remove_references(&mut self.layout, &missing) {
            self.writer.save(&self.layout, &self.settings);
        }
        for old in &mut self.undo {
            remove_references(&mut old.layout, &missing);
        }
        true
    }
    fn renamed_item(&mut self, path: &Path, to: &Path) {
        let mut changed = self.layout.update_file(path, Some(to));
        for t in self.layout.groups.iter_mut().flat_map(|g| &mut g.tabs) {
            if let Some(count) = t.order.opens.remove(path) {
                t.order.opens.insert(to.to_owned(), count);
                changed = true;
            }
            if let Some(i) = t.order.manual.iter().position(|p| p == path) {
                t.order.manual[i] = to.to_owned();
                changed = true;
            }
        }
        if changed {
            self.writer.save(&self.layout, &self.settings);
        }
        for old in &mut self.undo {
            old.layout.update_file(path, Some(to));
        }
        self.sync_catalog(true);
    }
    unsafe fn rename_item(&mut self, id: u64, proof: native::Edit, mut name: String) -> Result<()> {
        let path = &proof.path;
        // The in-place editor hides shortcut extensions, just like the icon caption.
        if let Some(ext) = path
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| s.eq_ignore_ascii_case("lnk") || s.eq_ignore_ascii_case("url"))
        {
            if !Path::new(&name)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            {
                name.push('.');
                name.push_str(ext);
            }
        }
        if !self.permitted(path) || !self.confirm_edit(id, &proof) {
            return Ok(());
        }
        match file_menu::rename(self.hub, path, name, || self.confirm_edit(id, &proof)) {
            Ok(Some(next)) => {
                self.panels[&id].files().clear();
                self.mark_shell_change();
                self.renamed_item(path, &next);
            }
            Ok(None) => {}
            Err(err) if self.isolated => return Err(err),
            Err(err) => ui::message(self.hub, &format!("无法重命名。{err}")),
        }
        self.paint(None)
    }
    pub(super) unsafe fn start_edit(&mut self, id: u64, index: usize) -> Result<()> {
        if self.recent_page(id) {
            return Ok(());
        }
        let Some(path) = self.path(id, index) else {
            return Ok(());
        };
        let files = self.panels[&id].files();
        if self.display_settings().style(id).labels {
            if self.confirm_selection(id, std::slice::from_ref(&path)) {
                files.edit_label(index);
            }
        } else if !self.isolated {
            let proof = match files.edit_proof(path) {
                Ok(edit) => edit,
                Err(e) => {
                    if e.kind() != std::io::ErrorKind::WouldBlock {
                        files.clear();
                    }
                    self.report(&e.to_string());
                    return Ok(());
                }
            };
            if let Some(name) =
                ui::ask_filename(self.hub, &view::filename(&proof.path), proof.path.is_dir())
            {
                return self.rename_item(id, proof, name);
            }
        }
        Ok(())
    }
    pub(super) unsafe fn file_menu(&mut self, id: u64, index: usize, point: Point) -> Result<()> {
        let paths = self.selection_paths(id, index);
        if paths.is_empty() {
            return Ok(());
        }
        self.first_click = None;
        if self.isolated {
            println!("SHELL {}", file_menu::inspect(&paths)?);
            return Ok(());
        }
        if self.recent_page(id) {
            let Some(path) = self.path(id, index) else {
                return Ok(());
            };
            match ui::recent_menu(self.hub, point, self.panels[&id].dpi as u32, self.dark())? {
                Some(Action::Location) => {
                    if let Err(e) = file_menu::reveal(&path) {
                        self.report(&format!("无法打开所在位置。{e}"));
                    }
                }
                Some(Action::Forget) => {
                    if let Some(folder) = self.catalog.recent.as_ref() {
                        if let Some(entry) = self
                            .catalog
                            .lists
                            .get(folder)
                            .and_then(|l| l.entries.iter().find(|r| r.path == path))
                            .and_then(|r| r.entry.as_ref())
                        {
                            if let Err(e) = crate::recent::remove(folder, entry) {
                                self.report(&e.to_string())
                            }
                        }
                    }
                    self.sync_catalog(true);
                }
                _ => {}
            }
            return Ok(());
        }
        if !self.confirm_selection(id, &paths) {
            return Ok(());
        }
        match file_menu::show(self.hub, &paths, point, || {
            self.confirm_selection(id, &paths)
        }) {
            Ok(Outcome::Rename) if paths.len() == 1 => return self.start_edit(id, index),
            Ok(Outcome::Invoked { changed }) => {
                if self.removed_items(&paths) || changed {
                    self.mark_shell_change();
                    self.sync_catalog(true);
                }
            }
            Err(e) => ui::message(self.hub, &format!("无法完成系统菜单操作。{e}")),
            _ => {}
        }
        self.hover = None;
        self.loaded();
        self.paint(None)
    }
    pub(super) unsafe fn file_events(&mut self) -> Result<()> {
        let ids = self.panels.keys().copied().collect::<Vec<_>>();
        for id in ids {
            while let Some(event) = self.panels.get(&id).and_then(|p| p.files().pop()) {
                match event {
                    Event::Drag(index, p, right) if self.drag.is_none() && button_down(!right) => {
                        self.begin_files(id, index, p, right, host::cursor())?;
                    }
                    Event::Drag(..) => {}
                    Event::ToggleSection(index) => {
                        if let Some(key) = self.pages.get(&id).and_then(|p| p.section(index)) {
                            let Some(g) = self.layout.group_mut(id) else {
                                continue;
                            };
                            g.tabs[g.active].order.collapsed ^= 1 << key;
                            self.invalidate_page(id);
                            self.writer.save(&self.layout, &self.settings);
                            self.paint(Some(id))?;
                        }
                    }
                    Event::SelectionError(message) => self.report(&message),
                    Event::Rename(proof, name) => {
                        if !self.recent_page(id) {
                            self.rename_item(id, proof, name)?;
                        }
                    }
                    Event::Menu(p) => {
                        let pt = self.panels[&id].rect.to_screen(p);
                        self.menu(id, self.hit(id, p), pt)?;
                    }
                    Event::Scroll => {
                        self.scroll.insert(id, self.panels[&id].files().scroll_y());
                        self.scroll_paint(id)?;
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) unsafe fn activate_file(&mut self, id: u64, index: usize) -> Result<()> {
        let Some(path) = self.path(id, index) else {
            return Ok(());
        };
        let internal =
            self.display_settings().style(id).internal && (self.isolated || !key(VK_MENU));
        let dir = self
            .layout
            .group(id)
            .and_then(|g| self.directory(id, g.active));
        let folder = dir
            .as_ref()
            .and_then(|dir| self.catalog.lists.get(dir))
            .is_some_and(|l| l.entries.iter().any(|r| r.path == path && r.folder));
        if let Some(g) = self.layout.group_mut(id) {
            let tab = &mut g.tabs[g.active];
            if tab.root().is_some()
                && (tab.order.opens.len() < MAX_LINKS || tab.order.opens.contains_key(&path))
            {
                let count = tab.order.opens.entry(path.clone()).or_default();
                *count = count.saturating_add(1);
                let sort_by_opens = tab.order.by == Sort::Opens;
                self.writer.save(&self.layout, &self.settings);
                if sort_by_opens {
                    self.invalidate_page(id);
                    self.request_render();
                }
            }
        }
        if internal && folder {
            self.go(id, Go::Enter(path))?;
        } else if !self.isolated {
            if self.above.is_some() {
                self.toggle_above()?;
            }
            ui::open(self.hub, &path)
        }
        Ok(())
    }
    pub(super) unsafe fn clipboard_changed(&mut self) -> Result<()> {
        if self.lab {
            return Ok(());
        }
        let cut = crate::clipboard::read()
            .filter(|(_, cut)| *cut)
            .map_or_else(Vec::new, |v| v.0);
        if self.cut != cut {
            self.cut = cut;
            for panel in self.panels.values() {
                panel.files().set_cut(&self.cut);
            }
            self.request_render();
        }
        Ok(())
    }
    unsafe fn new_folder(&mut self, id: u64) {
        let Some(index) = self.layout.group(id).map(|g| g.active) else {
            return;
        };
        let Some(dir) = self.destination(id, index) else {
            return;
        };
        if !self.permitted(&dir) {
            return;
        }
        for n in 1..10000 {
            let path = dir.join(if n == 1 {
                "新建文件夹".to_owned()
            } else {
                format!("新建文件夹 ({n})")
            });
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    self.mark_shell_change();
                    self.categories.remove(&(id, index));
                    if let Some(tab) = self
                        .layout
                        .group_mut(id)
                        .and_then(|g| g.tabs.get_mut(index))
                    {
                        let order = &mut tab.order;
                        // A newly created folder belongs to the first date group (today).
                        if order.dates && order.collapsed & 1 != 0 {
                            order.collapsed &= !1;
                            self.writer.save(&self.layout, &self.settings);
                        }
                    }
                    self.pending_edit.insert(id, path.clone());
                    self.restore.insert(id, path);
                    self.sync_catalog(true);
                    return;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    self.report(&format!("无法新建文件夹。{e}"));
                    return;
                }
            }
        }
    }
    pub(super) unsafe fn file_keys(&mut self, id: u64, msg: &MSG) -> Result<bool> {
        let keycode = VIRTUAL_KEY(msg.wParam.0 as u16);
        let files = self.panels[&id].files();
        let ctrl = key(VK_CONTROL);
        let alt = key(VK_MENU);
        let shift = key(VK_SHIFT);
        let repeated = msg.lParam.0 & (1 << 30) != 0;
        let recent = self.recent_page(id);
        let selection = || files.paths_at(&files.selected());
        match keycode {
            VK_ESCAPE if files.manipulating() => return Ok(false),
            VK_LEFT if alt => self.go(id, Go::Back)?,
            VK_RIGHT if alt => self.go(id, Go::Forward)?,
            VK_BACK => self.go(id, Go::Back)?,
            VK_F5 => {
                self.refresh_files();
                self.request_render();
            }
            VK_RETURN if alt => {
                if !repeated && !self.lab {
                    let mut paths = selection();
                    if paths.is_empty() {
                        paths.extend(files.focused().and_then(|i| self.path(id, i)));
                    }
                    if !paths.is_empty() {
                        if let Err(e) = file_menu::properties(self.hub, &paths, host::cursor()) {
                            self.report(&format!("无法打开属性。{e}"));
                        }
                    }
                }
            }
            VK_RETURN => {
                if !repeated {
                    if let Some(i) = files.focused() {
                        self.activate_file(id, i)?
                    }
                }
            }
            VK_F2 if !recent => {
                if let Some(i) = files.focused() {
                    self.start_edit(id, i)?;
                }
            }
            VK_A if ctrl => files.select_all(),
            VK_N if ctrl && shift && !recent => {
                if !repeated {
                    self.new_folder(id);
                }
            }
            VK_Z if ctrl => {
                if !repeated {
                    self.undo_files();
                }
            }
            VK_V if ctrl && !recent => {
                if !repeated {
                    self.paste(id);
                }
            }
            VK_X if ctrl && recent => {}
            VK_C | VK_X if ctrl && !self.lab => {
                let paths = selection();
                if !paths.is_empty() && (keycode != VK_X || self.confirm_selection(id, &paths)) {
                    let copied = if shift && keycode == VK_C {
                        crate::clipboard::copy_paths(self.hub, &paths)
                    } else {
                        crate::clipboard::copy(&paths, keycode == VK_X)
                    };
                    if let Err(e) = copied {
                        self.report(&format!("无法操作剪贴板。{e}"));
                    }
                    self.clipboard_changed()?;
                }
            }
            VK_DELETE if !recent && !self.lab && !repeated => {
                let paths = selection();
                if !paths.is_empty() && self.confirm_selection(id, &paths) {
                    if let Err(e) = file_menu::delete(self.hub, &paths, shift, || {
                        self.confirm_selection(id, &paths)
                    }) {
                        if e.code() != HRESULT::from_win32(ERROR_CANCELLED.0) {
                            self.report(&format!("无法删除所选项目。{e}"));
                        }
                    }
                    if self.removed_items(&paths) {
                        self.panels[&id].files().clear();
                        self.mark_shell_change();
                    }
                    self.sync_catalog(true);
                    self.request_render();
                }
            }
            VK_APPS | VK_F10 if keycode == VK_APPS || shift => {
                if let Some(i) = files.focused() {
                    if let Some(r) = native::bounds(files.hwnd(), i) {
                        self.file_menu(
                            id,
                            i,
                            self.panels[&id]
                                .rect
                                .to_screen(files.area().to_screen(r.center())),
                        )?;
                    }
                } else {
                    self.menu(id, Hit::Blank, self.panels[&id].rect.center())?;
                }
            }
            _ => {
                // Avoid materializing a large selection for ordinary list navigation.
                if !self.lab
                    && !repeated
                    && files.hwnd() == msg.hwnd
                    && !matches!(keycode, VK_SHIFT | VK_MENU | VK_CONTROL | VK_LWIN | VK_RWIN)
                    && (keycode == VK_SPACE || ctrl || shift || alt || key(VK_LWIN) || key(VK_RWIN))
                {
                    let selected = selection();
                    if !selected.is_empty()
                        && crate::preview::preview(&selected, keycode, ctrl, shift, alt)
                    {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(super) unsafe fn list_input(&mut self, id: u64, msg: &MSG, local: Point) -> Result<bool> {
        let panel = &self.panels[&id];
        let files = panel.files();
        let p = files.area().to_screen(local);
        match msg.message {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                panel.raise();
                for (&other, panel) in &self.panels {
                    if other != id {
                        panel.files().clear();
                    }
                }
                let _ = SetFocus(Some(msg.hwnd));
                self.first_click = native::hit(msg.hwnd, local)
                    .and_then(|i| self.path(id, i))
                    .map(|path| (id, path));
            }
            WM_LBUTTONDBLCLK => {
                if files.double_blank(local) {
                    self.go(id, Go::Back)?;
                    return Ok(true);
                }
                match self.hit(id, p) {
                    Hit::Item(i)
                        if self.first_click.take().is_some_and(|(k, path)| {
                            k == id && self.path(id, i).as_ref() == Some(&path)
                        }) =>
                    {
                        self.activate_file(id, i)?
                    }
                    _ => {}
                }
                return Ok(true);
            }
            WM_XBUTTONUP => {
                self.go(
                    id,
                    if msg.wParam.0 >> 16 == 1 {
                        Go::Back
                    } else {
                        Go::Forward
                    },
                )?;
                return Ok(true);
            }
            WM_SYSKEYDOWN | WM_KEYDOWN => return self.file_keys(id, msg),
            WM_MOUSEWHEEL if msg.wParam.0 & 8 != 0 => {
                self.wheel(
                    id,
                    panel.rect.local(local),
                    (msg.wParam.0 >> 16) as i16,
                    true,
                )?;
                return Ok(true);
            }
            WM_MOUSEMOVE => {
                files.hover(Some(local));
                if self.hover != Some((id, Hit::Blank)) {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: msg.hwnd,
                        ..Default::default()
                    };
                    if !self.isolated {
                        let _ = TrackMouseEvent(&mut track);
                    }
                    self.over(Some((id, Hit::Blank)))?;
                }
            }
            0x2a3 => {
                files.hover(None);
                self.timer(T_FOLD, 220);
                self.over(None)?;
            }
            _ => {}
        }
        Ok(false)
    }
}
