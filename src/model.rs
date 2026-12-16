use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf, Prefix};

const MAX_GROUPS: usize = 64;
const MAX_TABS: usize = 32;
pub(crate) const MAX_LINKS: usize = 10_000;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub groups: Vec<Group>,
    #[serde(default)]
    pub displays: crate::displays::Profiles,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: u64,
    pub rect: Placement,
    pub folded: bool,
    pub tabs: Vec<Tab>,
    pub active: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub display: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub title: String,
    pub content: Content,
    #[serde(default)]
    pub compact: bool,
    #[serde(default)]
    pub order: Order,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Sort {
    Manual,
    #[default]
    Name,
    Modified,
    Created,
    Kind,
    Size,
    Opens,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Order {
    pub by: Sort,
    pub descending: bool,
    pub mixed: bool,
    pub dates: bool,
    pub collapsed: u8,
    pub manual: Vec<PathBuf>,
    pub opens: BTreeMap<PathBuf, u32>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub text: String,
    pub done: bool,
    pub remind_at: Option<u64>,
}

impl Tab {
    pub fn new(title: String, content: Content) -> Self {
        let by = match &content {
            Content::Folder(_) => Sort::Name,
            _ => Sort::Manual,
        };
        Self {
            title,
            content,
            compact: false,
            order: Order {
                by,
                ..Default::default()
            },
        }
    }

    pub fn root(&self) -> Option<&Path> {
        match &self.content {
            Content::Folder(p) | Content::Managed(p) => Some(p),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Content {
    Links(Vec<PathBuf>),
    Folder(PathBuf),
    Managed(PathBuf),
    Recent,
    Notes(Vec<Note>),
}

impl Group {
    pub fn current(&self) -> &Tab {
        &self.tabs[self.active]
    }
}

pub(crate) fn lexical_path_key(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if !path.is_absolute() || text.contains('\0') || text.encode_utf16().count() > 32_767 {
        return None;
    }
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let mut key = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => format!("{}:", letter as char),
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) if !share.is_empty() => {
            format!(r"\\{}\{}", server.to_str()?, share.to_str()?)
        }
        _ => return None,
    };
    for part in parts {
        match part {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => {
                key.push('\\');
                key.push_str(name.to_str()?);
            }
            _ => return None,
        }
    }
    Some(key.to_lowercase())
}

impl Placement {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        let rect = self;
        if !(160..=32_768).contains(&rect.w)
            || !(96..=32_768).contains(&rect.h)
            || rect.x.unsigned_abs() > 1_000_000
            || rect.y.unsigned_abs() > 1_000_000
            || rect.display.contains('\0')
        {
            return Err("invalid placement");
        }
        Ok(())
    }
}
impl Layout {
    pub fn new(groups: Vec<Group>) -> Self {
        Self {
            groups,
            ..Default::default()
        }
    }
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        self.displays.validate()?;
        if self.groups.len() > MAX_GROUPS {
            return Err("too many groups");
        }
        let mut ids = HashSet::new();
        let mut links = HashSet::new();
        for group in &self.groups {
            if group.id == 0 || !ids.insert(group.id) {
                return Err("invalid group id");
            }
            group.rect.validate()?;
            if group.tabs.len() > MAX_TABS || group.active >= group.tabs.len() {
                return Err("invalid tab count or selection");
            }
            for tab in &group.tabs {
                if tab.title.trim().is_empty()
                    || tab.title.chars().count() > 128
                    || tab.title.chars().any(char::is_control)
                {
                    return Err("invalid title");
                }
                if tab.order.manual.len() > MAX_LINKS
                    || tab.order.opens.len() > MAX_LINKS
                    || tab
                        .order
                        .manual
                        .iter()
                        .chain(tab.order.opens.keys())
                        .any(|p| lexical_path_key(p).is_none())
                {
                    return Err("invalid sort history");
                }
                match &tab.content {
                    Content::Recent => {}
                    Content::Notes(notes) => {
                        if notes.len() > MAX_LINKS
                            || notes.iter().any(|n| {
                                n.text.is_empty() || n.text.contains('\0') || n.text.len() > 16384
                            })
                        {
                            return Err("invalid notes");
                        }
                    }
                    Content::Folder(path) | Content::Managed(path) => {
                        lexical_path_key(path).ok_or("invalid folder")?;
                    }
                    Content::Links(paths) => {
                        if paths.len() > MAX_LINKS - links.len() {
                            return Err("too many links");
                        }
                        for path in paths {
                            if !links.insert(lexical_path_key(path).ok_or("invalid link")?) {
                                return Err("duplicate link");
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn group(&self, id: u64) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn group_mut(&mut self, id: u64) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    pub fn add_group(&mut self, rect: Placement, tab: Tab) -> u64 {
        if self.groups.len() >= MAX_GROUPS {
            return 0;
        }
        let last = self.groups.iter().map(|g| g.id).max().unwrap_or(0);
        let id = last
            .checked_add(1)
            .unwrap_or_else(|| (1..).find(|&id| self.group(id).is_none()).unwrap());
        self.groups.push(Group {
            id,
            rect,
            folded: false,
            tabs: vec![tab],
            active: 0,
        });
        if self.validate().is_err() {
            self.groups.pop();
            return 0;
        }
        id
    }

    // Stage the complete change so a capacity failure leaves every tab in place.
    pub fn separate(&mut self, id: u64, index: usize, all: bool) -> Option<Vec<(usize, u64)>> {
        let source = self.group(id)?;
        if source.tabs.len() < 2 || index >= source.tabs.len() {
            return None;
        }
        let mut staged = self.clone();
        let mut moved = Vec::new();
        for (i, tab) in source.tabs.iter().enumerate() {
            let outgoing = if all { i != index } else { i == index };
            if !outgoing {
                continue;
            }
            if !staged.remove_tab(id, i - moved.len()) {
                return None;
            }
            let new_id = staged.add_group(source.rect.clone(), tab.clone());
            if new_id == 0 {
                return None;
            }
            moved.push((i, new_id));
        }
        *self = staged;
        Some(moved)
    }

    pub fn transfer(&mut self, from: u64, only: Option<usize>, to: u64, at: usize) -> bool {
        if from == to {
            return false;
        }
        let (Some(src), Some(dst)) = (self.group(from), self.group(to)) else {
            return false;
        };
        if only.is_some_and(|n| n >= src.tabs.len())
            || at > dst.tabs.len()
            || dst.tabs.len() + if only.is_some() { 1 } else { src.tabs.len() } > MAX_TABS
        {
            return false;
        }
        let include_all = only.is_none() || src.tabs.len() == 1;
        let (items, current) = if include_all {
            let pair = (src.tabs.clone(), src.active);
            self.remove_group(from);
            pair
        } else {
            let i = only.unwrap();
            let item = src.tabs[i].clone();
            self.remove_tab(from, i);
            (vec![item], 0)
        };
        let dst = self.group_mut(to).unwrap();
        dst.tabs.splice(at..at, items);
        dst.active = at + current;
        true
    }

    pub fn remove_group(&mut self, id: u64) -> bool {
        let Some(index) = self.groups.iter().position(|g| g.id == id) else {
            return false;
        };
        self.groups.remove(index);
        self.displays.forget(id);
        true
    }

    pub fn add_tab(&mut self, id: u64, tab: Tab) -> bool {
        let Some(group) = self.groups.iter().position(|g| g.id == id) else {
            return false;
        };
        self.groups[group].tabs.push(tab);
        if self.validate().is_err() {
            self.groups[group].tabs.pop();
            return false;
        }
        self.groups[group].active = self.groups[group].tabs.len() - 1;
        true
    }

    pub fn remove_tab(&mut self, id: u64, tab: usize) -> bool {
        let Some(group) = self.group_mut(id) else {
            return false;
        };
        if group.tabs.len() <= 1 || tab >= group.tabs.len() {
            return false;
        }
        group.tabs.remove(tab);
        if tab < group.active || group.active == group.tabs.len() {
            group.active -= 1;
        }
        true
    }

    pub fn insert_links(
        &mut self,
        id: u64,
        tab: usize,
        before_original_index: usize,
        paths: Vec<PathBuf>,
    ) -> bool {
        let Some(target) = self.group(id).and_then(|g| g.tabs.get(tab)) else {
            return false;
        };
        let Content::Links(original) = &target.content else {
            return false;
        };
        if paths.is_empty() || paths.len() > MAX_LINKS {
            return false;
        }
        let mut incoming = HashSet::new();
        let mut ordered = Vec::new();
        for path in paths {
            let Some(key) = lexical_path_key(&path) else {
                return false;
            };
            if incoming.insert(key) {
                ordered.push(path);
            }
        }
        let keep =
            |path: &PathBuf| !lexical_path_key(path).is_some_and(|key| incoming.contains(&key));
        let mut count = ordered.len();
        for t in self.groups.iter().flat_map(|group| &group.tabs) {
            if let Content::Links(paths) = &t.content {
                count += paths.iter().filter(|p| keep(p)).count();
                if count > MAX_LINKS {
                    return false;
                }
            }
        }
        let at = original
            .iter()
            .take(before_original_index)
            .filter(|p| keep(p))
            .count();
        for group in &mut self.groups {
            for (index, t) in group.tabs.iter_mut().enumerate() {
                if let Content::Links(paths) = &mut t.content {
                    paths.retain(keep);
                    if group.id == id && index == tab {
                        paths.splice(at..at, ordered.drain(..));
                    }
                }
            }
        }
        true
    }

    pub fn update_file(&mut self, old: &Path, new: Option<&Path>) -> bool {
        let Some(key) = lexical_path_key(old) else {
            return false;
        };
        for group in &mut self.groups {
            for (tab, entry) in group.tabs.iter_mut().enumerate() {
                let Content::Links(items) = &mut entry.content else {
                    continue;
                };
                let Some(index) = items
                    .iter()
                    .position(|path| lexical_path_key(path).as_ref() == Some(&key))
                else {
                    continue;
                };
                items.remove(index);
                if let Some(to) = new {
                    let id = group.id;
                    self.insert_links(id, tab, index, vec![to.to_owned()]);
                }
                return true;
            }
        }
        false
    }
    #[cfg(test)]
    pub fn unlink(&mut self, id: u64, tab: usize, paths: Vec<PathBuf>) -> bool {
        let Some(Tab {
            content: Content::Links(items),
            ..
        }) = self.group_mut(id).and_then(|g| g.tabs.get_mut(tab))
        else {
            return false;
        };
        let removed: HashSet<_> = paths.into_iter().collect();
        let before = items.len();
        items.retain(|p| !removed.contains(p));
        items.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Placement {
        Placement {
            display: "副屏".into(),
            x: -200,
            y: 30,
            w: 160,
            h: 96,
        }
    }

    fn tab(title: &str) -> Tab {
        Tab::new(title.into(), Content::Links(Vec::new()))
    }

    fn links(names: &str) -> Vec<PathBuf> {
        names
            .chars()
            .map(|c| PathBuf::from(format!(r"C:\测试\{c}")))
            .collect()
    }

    #[test]
    fn transfer_preserves_contents_and_selection() {
        let mut l = Layout::default();
        let a = l.add_group(rect(), tab("甲"));
        let b = l.add_group(rect(), tab("乙"));
        assert!(l.add_tab(
            a,
            Tab::new("丙".into(), Content::Managed(r"C:\notes".into()))
        ));
        assert!(!l.transfer(a, Some(2), b, 0));
        assert!(l.transfer(a, Some(1), b, 0));
        assert_eq!(l.group(a).unwrap().current().title, "甲");
        assert_eq!(l.group(b).unwrap().current().title, "丙");
        assert!(l.transfer(b, None, a, 1));
        assert_eq!(l.groups.len(), 1);
        assert_eq!(l.groups[0].active, 1);
        assert_eq!(l.groups[0].current().root(), Some(Path::new(r"C:\notes")));
        l.validate().unwrap();
    }

    #[test]
    fn separate_moves_references_once_and_respects_capacity() {
        let mut l = Layout::default();
        let id = l.add_group(rect(), tab("A"));
        assert!(l.add_tab(id, Tab::new("B".into(), Content::Links(links("b")))));
        assert!(l.add_tab(id, tab("C")));
        let mut full = l.clone();
        assert_eq!(l.separate(id, 1, false), Some(vec![(1, 2)]));
        assert_eq!(l.group(id).unwrap().current().title, "C");
        assert_eq!(
            l.group(2).unwrap().current().content,
            Content::Links(links("b"))
        );
        let mut all = full.clone();
        assert_eq!(all.separate(id, 1, true), Some(vec![(0, 2), (2, 3)]));
        assert_eq!(all.group(id).unwrap().current().title, "B");
        while full.groups.len() < MAX_GROUPS - 1 {
            assert_ne!(full.add_group(rect(), tab("x")), 0)
        }
        let before = full.clone();
        assert_eq!(full.separate(id, 0, true), None);
        assert_eq!(full, before);
    }
    #[test]
    fn shell_rename_preserves_position_and_removes_stale_duplicate() {
        let mut layout = Layout::default();
        let a = layout.add_group(rect(), tab("文档"));
        let b = layout.add_group(rect(), tab("待处理"));
        layout.insert_links(a, 0, 0, links("abc"));
        layout.insert_links(b, 0, 0, links("d"));
        assert!(layout.update_file(&links("b")[0], Some(&links("d")[0])));
        assert_eq!(
            layout.group(a).unwrap().current().content,
            Content::Links(links("adc"))
        );
        assert_eq!(
            layout.group(b).unwrap().current().content,
            Content::Links(vec![])
        );
        assert!(layout.update_file(&links("D")[0], None));
        assert_eq!(
            layout.group(a).unwrap().current().content,
            Content::Links(links("ac"))
        );
        assert!(layout.validate().is_ok());
    }
    #[test]
    fn drop_respects_old_insertion_point_and_unique_ownership() {
        let mut layout = Layout::default();
        let a = layout.add_group(rect(), tab("a"));
        let b = layout.add_group(rect(), tab("b"));
        assert!(layout.insert_links(a, 0, 0, links("abcd")));
        assert!(layout.insert_links(b, 0, 0, links("ef")));
        let mut incoming = links("eb");
        incoming.push("c:/测试/B".into());
        assert!(layout.insert_links(a, 0, 3, incoming));
        assert_eq!(
            layout.group(a).unwrap().current().content,
            Content::Links(links("acebd"))
        );
        assert_eq!(
            layout.group(b).unwrap().current().content,
            Content::Links(links("f"))
        );
        assert!(layout.insert_links(a, 0, usize::MAX, links("a")));
        assert!(layout.unlink(a, 0, links("e")));
        assert_eq!(
            layout.group(a).unwrap().current().content,
            Content::Links(links("cbda"))
        );
    }

    #[test]
    fn invalid_drop_and_read_only_targets_leave_source_untouched() {
        let mut layout = Layout::default();
        let id = layout.add_group(rect(), tab("a"));
        assert!(layout.insert_links(id, 0, 0, links("a")));
        assert!(layout.add_tab(
            id,
            Tab::new("映射".into(), Content::Folder(links("a").remove(0)))
        ));
        let previous = layout.clone();
        assert!(!layout.unlink(id, 1, links("a")));
        assert!(!layout.insert_links(id, 1, 0, links("a")));
        assert!(!layout.insert_links(id, 99, 0, links("a")));
        assert!(!layout.insert_links(id, 0, 0, vec![r"C:\测试\b".into(), "relative".into()]));
        assert_eq!(layout, previous);
    }

    #[test]
    fn deletion_keeps_selection_and_permits_empty_desktop() {
        let mut layout = Layout::default();
        let id = layout.add_group(rect(), tab("甲"));
        assert!(layout.add_tab(id, tab("乙")));
        assert!(layout.add_tab(id, tab("丙")));
        assert!(layout.remove_tab(id, 0));
        assert_eq!(layout.group(id).unwrap().current().title, "丙");
        assert!(layout.remove_tab(id, 1));
        assert_eq!(layout.group(id).unwrap().current().title, "乙");
        assert!(!layout.remove_tab(id, 0));
        assert!(layout.remove_group(id));
        assert_eq!(layout, Layout::default());
    }

    #[test]
    fn limits_apply_without_partial_mutation() {
        let mut layout = Layout::default();
        assert_eq!(
            layout.add_group(Placement { w: 159, ..rect() }, tab("a")),
            0
        );
        assert_eq!(layout.add_group(rect(), tab(&"🐈".repeat(129))), 0);
        let id = layout.add_group(rect(), tab(&"🐈".repeat(128)));
        assert_ne!(id, 0);
        for _ in 1..32 {
            assert!(layout.add_tab(id, tab("b")));
        }
        assert!(!layout.add_tab(id, tab("c")));
        for _ in 1..64 {
            assert_ne!(layout.add_group(rect(), tab("d")), 0);
        }
        assert_eq!(layout.add_group(rect(), tab("e")), 0);
        let paths = (0..10_000)
            .map(|i| PathBuf::from(format!(r"D:\{i}")))
            .collect();
        assert!(layout.insert_links(id, 0, 0, paths));
        assert!(layout.insert_links(id, 1, 0, vec![r"D:\15".into()]));
        let full = layout.clone();
        assert!(!layout.insert_links(id, 1, 0, links("x")));
        assert_eq!(layout, full);
    }
}
