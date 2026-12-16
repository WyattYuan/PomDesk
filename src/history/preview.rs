use crate::{model::Layout, preferences::BackupInfo};
use std::collections::BTreeMap;

pub(super) fn describe(
    current: &Layout,
    target: &Layout,
    id: String,
    date: String,
    manual: bool,
) -> BackupInfo {
    let mut added = Vec::new();
    let mut moved = Vec::new();
    let mut ranges = BTreeMap::new();
    for screen in target.displays.active() {
        ranges.insert(screen.as_str(), None);
    }
    for group in &target.groups {
        let rect = &group.rect;
        let range = ranges
            .entry(&rect.display)
            .or_default()
            .get_or_insert((rect.x, rect.x + rect.w));
        range.0 = range.0.min(rect.x);
        range.1 = range.1.max(rect.x + rect.w);
        match current.group(group.id) {
            None => added.push(group.current().title.clone()),
            Some(old) if old.rect != *rect => moved.push(group.current().title.clone()),
            _ => (),
        }
    }
    let removed = current
        .groups
        .iter()
        .filter(|group| target.group(group.id).is_none())
        .map(|group| group.current().title.clone())
        .collect();
    let displays = if ranges.is_empty() {
        "无显示器记录".to_owned()
    } else {
        ranges
            .keys()
            .map(|name| {
                name.strip_prefix(r"\\?\DISPLAY#")
                    .and_then(|s| s.split('#').next())
                    .unwrap_or_else(|| name.trim_start_matches(r"\\.\"))
            })
            .collect::<Vec<_>>()
            .join(" + ")
    };

    // A placement is relative to its own monitor. No physical origin or DPI
    // survives in the snapshot, so keep each monitor's local spacing.
    let mut offsets = BTreeMap::new();
    let mut right = None;
    for (screen, bounds) in ranges {
        if let Some((min, max)) = bounds {
            let shift = right.map_or(0, |x| x + 64 - min);
            offsets.insert(screen, shift);
            right = Some(max + shift);
        }
    }
    let boxes = target
        .groups
        .iter()
        .map(|group| {
            let r = &group.rect;
            [r.x + offsets[r.display.as_str()], r.y, r.w, r.h]
        })
        .collect();

    BackupInfo {
        id,
        date,
        displays,
        manual,
        boxes,
        added,
        removed,
        moved,
    }
}
