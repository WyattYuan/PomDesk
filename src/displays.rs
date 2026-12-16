use crate::{
    geometry::{dip, Screen},
    model::{Group, Layout, Placement},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

mod identity;
pub(crate) use identity::{monitor_id, stabilize};

// Group.rect is the sole editable copy for the active combination. The writer
// queues the entire Layout, so switching screens cannot retarget a queued save.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profiles {
    active: Vec<String>,
    saved: Vec<DisplayLayout>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DisplayLayout {
    screens: Vec<String>,
    positions: BTreeMap<u64, Placement>,
}

impl Profiles {
    pub(crate) fn active(&self) -> &[String] {
        &self.active
    }

    pub(crate) fn forget(&mut self, id: u64) {
        for profile in &mut self.saved {
            profile.positions.remove(&id);
        }
    }

    pub(crate) fn retain(&mut self, groups: &[Group]) {
        for profile in &mut self.saved {
            profile
                .positions
                .retain(|id, _| groups.iter().any(|g| g.id == *id));
        }
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.active.is_empty() && self.saved.is_empty() {
            return Ok(());
        }
        let mut seen = HashSet::new();
        for names in std::iter::once(&self.active).chain(self.saved.iter().map(|p| &p.screens)) {
            if names.is_empty()
                || !names.iter().all(|name| stable(name))
                || names.windows(2).any(|pair| pair[0] >= pair[1])
                || !seen.insert(names)
            {
                return Err("invalid display combination");
            }
        }
        for profile in &self.saved {
            for (id, rect) in &profile.positions {
                if *id == 0 || !profile.screens.contains(&rect.display) {
                    return Err("invalid display assignment");
                }
                rect.validate()?;
            }
        }
        Ok(())
    }
}

fn stable(name: &str) -> bool {
    !name.trim().is_empty() && !name.starts_with(r"\\.\") && !name.contains('\0')
}

pub(crate) fn identified(screens: &[Screen]) -> bool {
    !screens.is_empty()
        && screens.iter().enumerate().all(|(i, screen)| {
            stable(&screen.name)
                && screen.area.w > 0
                && screen.area.h > 0
                && screen.dpi > 0
                && screens[..i]
                    .iter()
                    .all(|s| !s.name.eq_ignore_ascii_case(&screen.name))
        })
}

/// Apply only a settled observation, after cancelling any in-progress drag.
/// Return true if the complete layout snapshot needs to be saved.
pub(crate) fn activate(layout: &mut Layout, screens: &[Screen]) -> bool {
    if !identified(screens) {
        return false;
    }
    let mut next: Vec<_> = screens.iter().map(|s| s.name.clone()).collect();
    next.sort_unstable();
    let profiles = &mut layout.displays;
    if profiles.active == next {
        // Screen::frame projects the original DIP values at the current DPI.
        // Never feed a temporary work-area clamp back into persistent state.
        return false;
    }
    let groups = &mut layout.groups;
    if profiles.active.is_empty() {
        // 0.6 stored only individual interface paths. Preserve a disconnected
        // monitor's original placements even on a first launch without it.
        let aliases = identity::aliases(groups.iter().map(|g| g.rect.display.as_str()));
        for group in groups.iter_mut() {
            let name = &mut group.rect.display;
            if !next.contains(name) {
                if let Some(alias) = aliases.get(name) {
                    name.clone_from(alias);
                }
            }
            if stable(name) && !profiles.active.contains(name) {
                profiles.active.push(name.clone());
            }
        }
        if profiles.active.is_empty() {
            profiles.active.clone_from(&next);
        } else if profiles.active.len() == 1 && !next.contains(&profiles.active[0]) {
            // All old boxes were on an external display that is now absent.
            profiles.active.push(screens[0].name.clone());
        }
        profiles.active.sort_unstable();
    }
    let mut incoming = profiles
        .saved
        .iter()
        .position(|p| p.screens == next)
        .map(|i| profiles.saved.swap_remove(i).positions);
    if profiles.active != next {
        profiles.saved.push(DisplayLayout {
            screens: std::mem::replace(&mut profiles.active, next),
            positions: groups
                .iter()
                .filter(|g| stable(&g.rect.display))
                .map(|g| (g.id, g.rect.clone()))
                .collect(),
        });
    }

    let mut pending = Vec::new();
    for (i, group) in groups.iter_mut().enumerate() {
        if let Some(rect) = incoming
            .as_mut()
            .and_then(|positions| positions.remove(&group.id))
        {
            group.rect = rect;
        } else if incoming.is_some() || !profiles.active.contains(&group.rect.display) {
            pending.push(i);
        }
    }
    // Keep known boxes still. Only new or displaced boxes need a vacant slot.
    for (n, &index) in pending.iter().enumerate() {
        let screen = screens
            .iter()
            .find(|s| s.name == groups[index].rect.display)
            .unwrap_or(&screens[0]);
        let others = groups
            .iter()
            .enumerate()
            .filter(|(i, g)| g.rect.display == screen.name && !pending[n..].contains(i))
            .map(|(_, g)| &g.rect);
        groups[index].rect = vacant(screen, &groups[index].rect, others);
    }
    true
}

fn vacant<'a>(
    screen: &Screen,
    original: &Placement,
    others: impl Iterator<Item = &'a Placement>,
) -> Placement {
    let mut rect = original.clone();
    rect.display.clone_from(&screen.name);
    let width = dip(screen.area.w, screen.dpi);
    let height = dip(screen.area.h, screen.dpi);
    // Leave room for another visible title when several full-size boxes
    // have to share a smaller screen for the first time.
    if rect.w >= width {
        rect.w = (width - 64).max(160);
    }
    if rect.h >= height {
        rect.h = (height - 96).max(96);
    }
    let max_x = (width - rect.w).max(0);
    let max_y = (height - rect.h).max(0);
    rect.x = rect.x.clamp(0, max_x);
    rect.y = rect.y.clamp(0, max_y);
    let occupied: Vec<_> = others.map(|p| screen.frame(p, false)).collect();
    let mut best = rect.clone();
    let mut score = (usize::MAX, usize::MAX);
    for (x, y) in std::iter::once((rect.x, rect.y)).chain(
        (0..=max_y)
            .step_by(32)
            .flat_map(|y| (0..=max_x).step_by(48).map(move |x| (x, y))),
    ) {
        rect.x = x;
        rect.y = y;
        let title = screen.frame(&rect, true);
        let frame = screen.frame(&rect, false);
        let mut overlaps = (0, 0);
        for other in &occupied {
            if frame.x < other.right()
                && other.x < frame.right()
                && frame.y < other.bottom()
                && other.y < frame.bottom()
            {
                overlaps.1 += 1;
                if title.y < other.y + title.h && other.y < title.bottom() {
                    overlaps.0 += 1;
                }
            }
        }
        if overlaps == (0, 0) {
            return rect;
        }
        if overlaps < score {
            score = overlaps;
            best.clone_from(&rect);
        }
    }
    best
}

#[cfg(test)]
mod tests;
