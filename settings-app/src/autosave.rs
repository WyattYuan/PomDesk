//! Only the desktop process writes preferences. Keep at most one request in
//! flight and one newer snapshot, even during rapid input. Closing waits for
//! acknowledgement of the last completed interaction.
use super::*;

#[derive(Default)]
pub(super) struct AutoSave {
    pending: Option<Settings>,
    next: Option<Settings>,
    previous: Option<Settings>,
    after: Option<Management>,
    closing: bool,
    sliding: bool,
}

impl AutoSave {
    fn intended(&self) -> Option<&Settings> {
        self.next.as_ref().or(self.pending.as_ref())
    }

    // A repeated click or an already-default reset must not offer to undo an
    // unrelated previous change. Record the local value before coalescing.
    fn remember(&mut self, base: &Settings, value: &Settings) -> bool {
        let current = self.intended().unwrap_or(base);
        if current == value {
            return false;
        }
        self.previous = Some(current.clone());
        true
    }

    fn submit(
        &mut self,
        baseline: &rebase::Baseline,
        next: Settings,
        force: bool,
    ) -> Option<EditorEvent> {
        if let Some(pending) = &self.pending {
            self.next = (force || next != *pending).then_some(next);
            return None;
        }
        if !force && baseline.settings == next {
            return None;
        }
        let request = baseline.save(&next);
        self.pending = Some(next);
        Some(request)
    }
}

impl Editor {
    #[cfg(feature = "snapshots")]
    pub(super) fn previewing_only(&self) -> bool {
        self.autosave.sliding
            && self.autosave.pending.is_none()
            && self.draft.defaults.opacity != self.baseline.settings.defaults.opacity
    }

    fn preferences(&self) -> Settings {
        let mut settings = self.draft.clone();
        if let Some(edit) = &self.selected {
            edit.clone().cancel(&mut settings.rules.entries);
        }
        settings
    }

    pub(super) fn preview_slider(&mut self, cx: &mut Context<Self>) {
        self.autosave.sliding = true;
        if self.hosted {
            emit(self.baseline.preview(&self.preferences()));
        }
        cx.notify();
    }

    pub(super) fn release_slider(&mut self, cx: &mut Context<Self>) {
        if self.autosave.sliding {
            // Also clear the host preview if the thumb returned to its start.
            self.changed(cx);
        }
    }

    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.commit_input(cx);
    }

    fn commit_input(&mut self, cx: &mut Context<Self>) -> bool {
        let finish_preview = std::mem::take(&mut self.autosave.sliding);
        let next = self.preferences();
        let changed = self.autosave.remember(&self.baseline.settings, &next);
        self.message.clear();
        self.show_undo = false;
        if !self.hosted {
            self.baseline.settings = next;
        } else if let Some(request) = self.autosave.submit(&self.baseline, next, finish_preview) {
            emit(request);
        }
        cx.notify();
        changed
    }

    pub(super) fn changed_with_undo(&mut self, message: &'static str, cx: &mut Context<Self>) {
        let changed = self.commit_input(cx);
        self.report(message, false, cx);
        self.show_undo = changed;
    }

    pub(super) fn undo_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_some() || self.saving || self.autosave.sliding {
            return;
        }
        if let Some(settings) = self.autosave.previous.take() {
            self.draft = settings;
            self.sync_fields(window, cx);
            self.changed(cx);
        }
    }

    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dark = apply_theme(self.draft.theme, window.appearance(), cx);
        self.set_text(Field::Days, self.draft.backup_days.to_string(), window, cx);
        self.set_text(Field::Exclude, self.draft.rules.exclude.clone(), window, cx);
        self.sync_sliders(window, cx);
    }

    pub(super) fn finish_field(&mut self, field: Field, cx: &mut Context<Self>) {
        if self.input(field).read(cx).is_composing() {
            return;
        }
        let value = self.text(field, cx);
        match field {
            Field::Days => match value.parse::<u32>() {
                Ok(days @ 1..=3650) if days != self.draft.backup_days => {
                    self.draft.backup_days = days
                }
                Ok(1..=3650) => return,
                _ => {
                    self.report(
                        format!(
                            "请输入 1 至 3650 天。当前仍为 {} 天。",
                            self.draft.backup_days
                        ),
                        true,
                        cx,
                    );
                    return;
                }
            },
            Field::Exclude if value != self.draft.rules.exclude => self.draft.rules.exclude = value,
            _ => return,
        }
        self.changed(cx);
    }

    pub(super) fn finish_fields(&mut self, cx: &mut Context<Self>) {
        if self.page == Page::Backups {
            self.finish_field(Field::Days, cx);
        } else if self.page == Page::Organize && self.selected.is_none() {
            self.finish_field(Field::Exclude, cx);
        }
    }

    pub(super) fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.finish_fields(cx);
        self.autosave.after = None;
        self.autosave.closing = self.autosave.pending.is_some();
        !self.autosave.closing
    }

    pub(super) fn defer_request(&mut self, command: Management) -> bool {
        if self.autosave.pending.is_none() {
            return false;
        }
        self.autosave.after = Some(command);
        self.saving = true;
        true
    }

    pub(super) fn applied(&mut self, open: Opening, window: &mut Window, cx: &mut Context<Self>) {
        if open.revision != self.baseline.revision {
            return;
        }
        let Some(sent) = self.autosave.pending.take() else {
            return;
        };
        let before = std::mem::replace(&mut self.baseline.settings, open.settings);
        let backups_changed = before.backup_path != self.baseline.settings.backup_path;
        self.default_storage = open.default_storage;
        self.startup_legacy = open.startup_legacy;
        self.cli_path = open.cli_path;
        self.update_boxes(open.boxes, open.targets, open.mappings, open.box_info);
        if self.draft == sent && self.draft != self.baseline.settings {
            self.draft.clone_from(&self.baseline.settings);
            self.sync_fields(window, cx);
        }
        if let Some(latest) = self.autosave.next.take() {
            if let Some(event) = self.autosave.submit(&self.baseline, latest, true) {
                emit(event);
            }
        } else if self.autosave.closing {
            window.remove_window();
        } else if let Some(command) = self.autosave.after.take() {
            self.saving = false;
            self.request(command, cx);
        } else if backups_changed && self.page == Page::Backups {
            self.request(Management::ListBackups, cx);
        }
        cx.notify();
    }

    pub(super) fn rejected(
        &mut self,
        revision: u64,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if revision != self.baseline.revision || self.autosave.pending.is_none() {
            return;
        }
        self.autosave = AutoSave::default();
        self.saving = false;
        self.selected = None;
        self.draft.clone_from(&self.baseline.settings);
        self.sync_fields(window, cx);
        let detail = reason.strip_prefix("设置未保存。").unwrap_or(&reason);
        self.report(format!("已恢复上次保存的设置。{detail}"), true, cx);
    }

    // A desktop edit can overtake an in-flight save. Rebase only the last
    // completed interaction. The visible draft might also contain a held
    // slider, an unfinished rule or a new row which must never be submitted.
    pub(super) fn rebase_pending(&self, open: &Opening) -> Option<Settings> {
        let mut intended = self.autosave.intended()?.clone();
        self.baseline.clone().refresh(&mut intended, open)?;
        Some(intended)
    }

    pub(super) fn after_refresh(
        &mut self,
        intended: Option<Settings>,
        conflict: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let previous = std::mem::take(&mut self.autosave);
        self.show_undo = false;
        let closing = previous.closing && !conflict;
        if let Some(intended) = intended
            && let Some(request) = self.autosave.submit(&self.baseline, intended, false)
        {
            self.autosave.closing = closing;
            emit(request);
        }
        if previous.sliding && !closing {
            self.preview_slider(cx);
        }
        closing && self.autosave.pending.is_none()
    }
}
