use crate::model::{lexical_path_key, Layout};
use serde_json::Value;
use std::{io, path::Path};

pub use crate::preferences::{Overrides, Settings, Style};
impl Settings {
    pub fn editable(&self) -> Self {
        let mut data = self.clone();
        data.loose.clear();
        data
    }
    pub fn merge_draft(&self, base: &Self, next: &mut Self, layout: &Layout) -> Result<(), String> {
        if self.editable() != *base || !next.references_exist(layout) {
            return Err("设置或盒子已变化，请取消后重新打开。".into());
        }
        next.loose.clone_from(&self.loose);
        next.validate().map_err(str::to_owned)
    }

    pub(crate) fn references_exist(&self, layout: &Layout) -> bool {
        self.boxes
            .keys()
            .chain(self.custom_fonts.keys())
            .all(|&id| layout.group(id).is_some())
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if !(1..=3650).contains(&self.backup_days) {
            return Err("备份保留天数须为 1 至 3650 天。");
        }
        for dir in [&self.backup_path, &self.storage_root] {
            if !dir.is_empty() && lexical_path_key(Path::new(dir)).is_none() {
                return Err("备份路径和收纳根目录须为绝对路径。");
            }
        }
        if self
            .rules
            .entries
            .iter()
            .any(|r| r.invalid_target() || r.invalid_patterns())
        {
            return Err("请检查整理规则中的目标和条件。");
        }
        Ok(())
    }

    pub(crate) fn disable_automatic_moves(&mut self) {
        self.rules.startup = false;
        self.rules.realtime = false;
        for rule in &mut self.rules.entries {
            rule.automatic = false;
        }
    }

    pub(crate) fn decode(mut value: Value) -> io::Result<Self> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
        let fields = value
            .as_object_mut()
            .ok_or_else(|| invalid("设置格式无效。"))?;
        let legacy = fields.remove("takeover").is_some() || !fields.contains_key("backup_days");
        // 1.0.3 wrote this preference even when it was off. Retire only that
        // boolean, retaining the forward-compatibility check for unknown data.
        if fields.get("single_click").is_some_and(Value::is_boolean) {
            fields.remove("single_click");
        }
        let known = serde_json::to_value(Self::default())?;
        if fields.keys().any(|key| known.get(key).is_none()) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "设置含有当前版本无法读取的字段。",
            ));
        }
        let mut settings: Self = serde_json::from_value(value)?;
        if legacy {
            settings.disable_automatic_moves();
            if settings.hotkey && settings.hotkey_text.is_empty() {
                settings.hotkey_text = "Ctrl+Alt+P".into();
            }
        }
        settings.validate().map_err(invalid)?;
        Ok(settings)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_edit_preserves_unrelated_changes_and_rejects_stale_drafts() {
        let mut live = Settings::default();
        let layout = Layout::default();
        let base = live.editable();
        let mut draft = base.clone();
        draft.defaults.icon_size = 64;
        live.loose.insert("untouched".into());
        draft.hotkey = true;
        live.merge_draft(&base, &mut draft, &layout).unwrap();
        assert!(draft.hotkey && draft.loose == live.loose);
        draft.boxes.entry(123).or_default().opacity = Some(12);
        assert!(live.merge_draft(&base, &mut draft, &layout).is_err());
        draft.boxes.clear();
        live.snap = !live.snap;
        assert!(live.merge_draft(&base, &mut draft, &layout).is_err());
    }
    #[test]
    fn overrides_inherit_fields_and_survive_roundtrip() {
        let mut s = Settings::default();
        s.boxes.entry(1).or_default().opacity = Some(0);
        s.defaults.opacity = 80;
        s.defaults.icon_size = 64;
        let s: Settings = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(s.style(1).opacity, 0);
        assert_eq!(s.style(1).icon_size, 64);
        assert_eq!(s.style(2).opacity, 80);
    }
}
