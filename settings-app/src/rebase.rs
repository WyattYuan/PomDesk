use crate::preferences::{EditorEvent, Opening, Settings};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone)]
pub(super) struct Baseline {
    pub revision: u64,
    pub settings: Settings,
}

impl Baseline {
    pub fn preview(&self, draft: &Settings) -> EditorEvent {
        EditorEvent::Preview(self.revision, draft.clone())
    }

    pub fn save(&self, draft: &Settings) -> EditorEvent {
        EditorEvent::Save(self.revision, draft.clone())
    }

    pub fn refresh(&mut self, draft: &mut Settings, open: &Opening) -> Option<Vec<&'static str>> {
        if open.revision <= self.revision {
            return None;
        }
        let mut conflicts = BTreeSet::new();
        if *draft == self.settings {
            draft.clone_from(&open.settings);
        } else if self.settings != open.settings {
            let base = serde_json::to_value(&self.settings).expect("serialize settings");
            let local = serde_json::to_value(&*draft).expect("serialize draft");
            let mut next =
                serde_json::to_value(&open.settings).expect("serialize current settings");
            for (key, field) in next.as_object_mut().expect("settings object") {
                if merge(&base[key], &local[key], field) {
                    conflicts.insert(match key.as_str() {
                        "defaults" | "boxes" | "fonts" | "custom_fonts" => "盒子外观与交互",
                        "rules" => "整理规则",
                        "hotkey" | "hotkey_text" => "桌面快捷键",
                        "storage_root" => "收纳根目录",
                        "backup_days" | "backup_path" => "备份设置",
                        _ => "常规设置",
                    });
                }
            }
            *draft = serde_json::from_value(next).expect("source fields share the settings schema");
        }
        let exists = |id: &u64| open.boxes.iter().any(|b| b.0 == *id);
        draft.boxes.retain(|id, _| exists(id));
        draft.custom_fonts.retain(|id, _| exists(id));
        self.revision = open.revision;
        self.settings.clone_from(&open.settings);
        Some(conflicts.into_iter().collect())
    }
}

// Rules have no stable ID, so a reordered list is a single edit. Map keys and
// individual style overrides merge independently, including newly added boxes.
fn merge(base: &Value, local: &Value, current: &mut Value) -> bool {
    if local == base || local == current {
        return false;
    }
    if current == base {
        current.clone_from(local);
        return false;
    }
    if let (Value::Object(local), Value::Object(current)) = (local, current) {
        let mut conflict = false;
        let keys: BTreeSet<_> = local
            .keys()
            .chain(base.as_object().into_iter().flat_map(|v| v.keys()))
            .collect();
        for key in keys {
            let next = local.get(key).unwrap_or(&Value::Null);
            if next == &base[key] {
                continue;
            }
            let field = current.entry(key.clone()).or_insert(Value::Null);
            conflict |= merge(&base[key], next, field);
            if field.is_null() {
                current.remove(key);
            }
        }
        return conflict;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opening(revision: u64, settings: Settings) -> Opening {
        Opening {
            default_storage: None,
            default_backup: String::new(),
            revision,
            settings,
            system: None,
            scope: None,
            startup_legacy: false,
            cli_path: Default::default(),
            boxes: vec![(1, "工作".into())],
            mappings: Default::default(),
            box_info: Default::default(),
            targets: vec![],
        }
    }
    #[test]
    fn save_uses_the_revision_that_was_actually_edited() {
        let mut base = Baseline {
            revision: 4,
            settings: Settings::default(),
        };
        let mut draft = base.settings.clone();
        draft.boxes.entry(1).or_default().opacity = Some(34);
        let queued = base.save(&draft);
        let preview = base.preview(&draft);
        let mut remote = base.settings.clone();
        remote.storage_root = "D:\\收纳".into();
        remote.rules.entries[0].target = "资料".into();
        remote.boxes.entry(1).or_default().icon_size = Some(70);
        let current = opening(6, remote.clone());
        assert!(base.refresh(&mut draft, &current).unwrap().is_empty());
        assert!(
            base.refresh(&mut draft, &opening(5, Settings::default()))
                .is_none()
        );
        assert!(matches!(queued, EditorEvent::Save(4, _)));
        assert!(matches!(preview, EditorEvent::Preview(4, _)));
        assert!(matches!(base.preview(&draft), EditorEvent::Preview(6, _)));
        let EditorEvent::Save(6, merged) = base.save(&draft) else {
            panic!("incorrect save revision")
        };
        assert_eq!(merged.style(1).opacity, 34);
        assert_eq!(merged.style(1).icon_size, 70);
        assert_eq!(merged.storage_root, remote.storage_root);
        assert_eq!(merged.rules, remote.rules);
    }
    #[test]
    fn simultaneous_changes_keep_live_values_and_report_conflicts() {
        let mut base = Baseline {
            revision: 1,
            settings: Settings::default(),
        };
        let mut draft = base.settings.clone();
        draft.defaults.radius = 17;
        draft.defaults.label_size = 20;
        draft.rules.entries.swap(0, 1);
        draft.boxes.entry(99).or_default().opacity = Some(23);
        let mut remote = base.settings.clone();
        remote.defaults.radius = 19;
        remote.rules.entries[0].target = "新目录".into();
        let current = opening(2, remote.clone());
        let conflicts = base.refresh(&mut draft, &current).unwrap();
        assert!(conflicts.contains(&"盒子外观与交互"));
        assert!(conflicts.contains(&"整理规则"));
        assert_eq!(draft.defaults.radius, 19);
        assert_eq!(draft.defaults.label_size, 20);
        assert_eq!(draft.rules.entries, remote.rules.entries);
        assert!(!draft.boxes.contains_key(&99));
    }
}
