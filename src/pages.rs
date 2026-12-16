use crate::{
    assets::Record,
    catalog::Listing,
    model::{Content, Group, Order, Sort, Tab, MAX_LINKS},
    preferences::{Rules, Style},
};
use std::{
    cmp::Ordering,
    collections::HashMap,
    path::{Path, PathBuf},
};
use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::{SystemInformation::GetLocalTime, Time::*},
        UI::Shell::StrCmpLogicalW,
    },
};

const SECTIONS: [&str; 4] = ["今天", "昨天", "本周早些时候", "更早"];
const DAY: u64 = 864_000_000_000;
fn day(st: &SYSTEMTIME) -> u64 {
    let mut ft = FILETIME::default();
    unsafe {
        if SystemTimeToFileTime(st, &mut ft).is_err() {
            return 0;
        }
    }
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) / DAY
}
fn local_day(value: u64) -> u64 {
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let ft = FILETIME {
        dwLowDateTime: value as _,
        dwHighDateTime: (value >> 32) as _,
    };
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err()
            || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err()
        {
            return 0;
        }
    }
    day(&local)
}
fn section(today: u64, weekday: u16, date: u64) -> usize {
    match today.saturating_sub(date) {
        0 => 0,
        1 => 1,
        age if age <= u64::from((weekday + 6) % 7) => 2,
        _ => 3,
    }
}
pub(crate) fn move_before(paths: &mut Vec<PathBuf>, items: &[PathBuf], at: usize) -> bool {
    if items.is_empty() || paths.len() > MAX_LINKS {
        return false;
    }
    let selected: std::collections::HashSet<_> = items.iter().collect();
    let pos = paths
        .iter()
        .take(at)
        .filter(|p| !selected.contains(p))
        .count();
    let (moved, mut rest): (Vec<_>, Vec<_>) =
        paths.iter().cloned().partition(|p| selected.contains(p));
    if moved.len() != selected.len() {
        return false;
    }
    rest.splice(pos..pos, moved);
    if *paths == rest {
        return false;
    }
    *paths = rest;
    true
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Debug)]
pub struct Slot {
    pub tab: usize,
    pub category: Option<usize>,
}

pub struct Page {
    pub group: Group,
    pub titles: Vec<Tab>,
    pub slots: Vec<Slot>,
    pub sections: Vec<(usize, String, bool)>,
    pub revision: u64,
}
impl Page {
    pub fn paths(&self) -> &[PathBuf] {
        match &self.group.current().content {
            Content::Links(items) => items,
            _ => &[],
        }
    }
    pub fn section(&self, index: usize) -> Option<usize> {
        let s = self.sections.iter().find(|(n, _, _)| *n == index)?;
        SECTIONS.iter().position(|&label| label == s.1)
    }
}
pub struct Input<'a> {
    pub group: &'a Group,
    pub dir: Option<&'a Path>,
    pub list: Option<&'a Listing>,
    pub style: Style,
    pub rules: &'a Rules,
    pub show_hidden: bool,
    pub category: Option<usize>,
}

pub fn build(input: Input<'_>) -> Page {
    let Input {
        group,
        dir,
        list,
        style,
        rules,
        show_hidden,
        category,
    } = input;
    let tab = group.current();
    let nested = dir != tab.root();
    let categories = style.categories && matches!(tab.content, Content::Folder(_)) && !nested;
    let mut rows = Vec::new();
    let mut nonempty = vec![false; rules.entries.len()];
    let mut filters = Vec::new();
    if categories {
        filters.extend(
            rules
                .entries
                .iter()
                .enumerate()
                .filter(|(_, r)| r.enabled)
                .map(|(i, _)| i),
        );
    }
    let rows_in = list.map_or(&[][..], |v| v.entries.as_slice());
    for (index, entry) in rows_in.iter().enumerate() {
        if entry.hidden && !show_hidden {
            continue;
        }
        let tag = if categories {
            let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
            let rule = rules.matching(&name, entry.folder || entry.shortcut_folder);
            rule.and_then(|r| rules.entries.iter().position(|v| std::ptr::eq(r, v)))
        } else {
            None
        };
        if let Some(i) = tag {
            nonempty[i] = true;
        }
        rows.push((index, tag));
    }
    if style.hide_empty {
        filters.retain(|i| nonempty[*i]);
    }
    let category = category.filter(|c| filters.contains(c));
    let mut titles = Vec::new();
    let mut slots = Vec::new();
    let mut active = 0;
    for (i, t) in group.tabs.iter().enumerate() {
        let base = Tab::new(t.title.clone(), Content::Links(Vec::new()));
        slots.push(Slot {
            tab: i,
            category: None,
        });
        if i != group.active {
            titles.push(base);
            continue;
        }
        active = titles.len();
        if categories && !filters.is_empty() {
            titles.push(Tab::new(
                if group.tabs.len() == 1 {
                    "全部".into()
                } else {
                    format!("{} · 全部", t.title)
                },
                Content::Links(Vec::new()),
            ));
            for f in filters.iter().copied() {
                let r = &rules.entries[f];
                let title = if r.name.trim().is_empty() {
                    &r.target
                } else {
                    &r.name
                };
                if Some(f) == category {
                    active = titles.len();
                }
                slots.push(Slot {
                    tab: i,
                    category: Some(f),
                });
                titles.push(Tab::new(title.clone(), Content::Links(Vec::new())));
            }
        } else {
            titles.push(base);
        }
    }
    let mut tabs = titles.clone();
    let view = &mut tabs[active];
    view.title = dir
        .filter(|_| nested)
        .and_then(Path::file_name)
        .map_or_else(
            || tab.title.clone(),
            |name| name.to_string_lossy().into_owned(),
        );
    view.compact = tab.compact;
    let mut sections = Vec::new();
    let paths = if matches!(tab.content, Content::Links(_)) {
        // A legacy reference is only a migration candidate. Explorer still owns the item.
        Vec::new()
    } else if matches!(tab.content, Content::Recent) {
        rows_in.iter().map(|e| e.path.clone()).collect()
    } else {
        let mut selected: Vec<_> = rows
            .into_iter()
            .filter(|(_, tag)| category.is_none() || *tag == category)
            .map(|(i, _)| &rows_in[i])
            .collect();
        sort(&mut selected, &tab.order);
        if tab.order.dates {
            group_dates(&selected, &tab.order, &mut sections)
        } else {
            selected.into_iter().map(|v| v.path.clone()).collect()
        }
    };
    view.content = Content::Links(paths);
    let group = Group {
        id: group.id,
        rect: group.rect.clone(),
        active,
        folded: group.folded,
        tabs,
    };
    Page {
        group,
        titles,
        slots,
        sections,
        revision: list.map_or(0, |l| l.revision),
    }
}

fn sort(rows: &mut [&Record], order: &Order) {
    if order.by == Sort::Name && !order.descending && !order.mixed {
        return;
    }
    let manual: HashMap<&Path, usize> = order
        .manual
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let rank = |e: &Record| manual.get(e.path.as_path()).copied().unwrap_or(usize::MAX);
    let compare = |a: &Record, b: &Record| match order.by {
        Sort::Manual => rank(a).cmp(&rank(b)),
        Sort::Name => {
            let name = |r: &Record| HSTRING::from(r.path.file_name().unwrap_or_default());
            unsafe { StrCmpLogicalW(&name(a), &name(b)) }.cmp(&0)
        }
        Sort::Created => a.created.cmp(&b.created),
        Sort::Modified => a.modified.cmp(&b.modified),
        Sort::Kind => {
            let ext = |e: &Record| {
                e.path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase()
            };
            ext(a).cmp(&ext(b))
        }
        Sort::Size => a.size.cmp(&b.size),
        Sort::Opens => order.opens.get(&a.path).cmp(&order.opens.get(&b.path)),
    };
    rows.sort_by(|a, b| {
        let first = if order.mixed || order.by == Sort::Manual {
            Ordering::Equal
        } else {
            b.folder.cmp(&a.folder)
        };
        first.then_with(|| {
            if order.descending {
                compare(b, a)
            } else {
                compare(a, b)
            }
        })
    });
}

fn group_dates(
    selected: &[&Record],
    order: &Order,
    sections: &mut Vec<(usize, String, bool)>,
) -> Vec<PathBuf> {
    let now = unsafe { GetLocalTime() };
    let today = day(&now);
    let mut buckets: [Vec<&Path>; 4] = Default::default();
    for row in selected {
        buckets[section(today, now.wDayOfWeek, local_day(row.modified))].push(&row.path);
    }
    let mut items = Vec::with_capacity(selected.len() + 4);
    for (i, files) in buckets.into_iter().enumerate() {
        if files.is_empty() {
            continue;
        }
        let closed = order.collapsed & (1 << i) != 0;
        sections.push((items.len(), SECTIONS[i].into(), closed));
        items.push(PathBuf::new());
        if !closed {
            items.extend(files.into_iter().map(Path::to_owned));
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monday_and_sunday_groups_are_disjoint() {
        assert_eq!([100, 99, 98, 96].map(|d| section(100, 1, d)), [0, 1, 3, 3]);
        assert_eq!(
            [100, 99, 98, 94, 93].map(|d| section(100, 0, d)),
            [0, 1, 2, 2, 3]
        );
        assert_eq!(section(100, 3, 98), 2);
    }
    #[test]
    fn insert_preserves_multiselection_order_and_invalid_selection_does_nothing() {
        let mut files = ["a", "b", "c", "d"].map(PathBuf::from).to_vec();
        assert!(move_before(&mut files, &["d".into(), "b".into()], 0));
        assert!(!move_before(&mut files, &["d".into(), "missing".into()], 2));
        assert_eq!(files, ["b", "d", "a", "c"].map(PathBuf::from));
    }
    #[test]
    fn sorting_descending_keeps_directory_at_top_and_inverts_size() {
        let folder = Record {
            path: "dir".into(),
            folder: true,
            ..Default::default()
        };
        let small = Record {
            path: "small".into(),
            size: 2,
            ..Default::default()
        };
        let big = Record {
            path: "big".into(),
            size: 100,
            ..Default::default()
        };
        let mut rows = vec![&small, &folder, &big];
        sort(
            &mut rows,
            &Order {
                by: Sort::Size,
                descending: true,
                ..Default::default()
            },
        );
        assert_eq!(rows.iter().map(|r| r.size).collect::<Vec<_>>(), [0, 100, 2]);
    }
}
