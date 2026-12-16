use crate::model::{Group, Layout};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Default)]
struct History {
    pages: Vec<(PathBuf, usize)>,
    index: usize,
}
pub enum Go {
    Enter(PathBuf),
    Back,
    Forward,
    Root,
}
type Key = (u64, usize);
#[derive(Default)]
pub struct Navigation(HashMap<Key, History>);
impl Navigation {
    pub fn current<'a>(&'a self, g: &Group, index: usize, root: &'a Path) -> &'a Path {
        self.0
            .get(&(g.id, index))
            .filter(|h| h.pages[0].0 == root)
            .map_or(root, |h| h.pages[h.index].0.as_path())
    }
    pub fn visit(&mut self, g: &Group, go: Go, scroll: usize) -> Option<usize> {
        let root = g.current().root()?;
        let h = self.0.entry((g.id, g.active)).or_default();
        if h.pages.first().is_none_or(|p| p.0 != root) {
            *h = History {
                pages: vec![(root.to_owned(), 0)],
                index: 0,
            };
        }
        h.pages[h.index].1 = scroll;
        match go {
            Go::Enter(path) if path.parent() == Some(&h.pages[h.index].0) => {
                h.pages.truncate(h.index + 1);
                h.pages.push((path, 0));
                h.index += 1;
            }
            Go::Back if h.index > 0 => h.index -= 1,
            Go::Forward if h.index + 1 < h.pages.len() => h.index += 1,
            Go::Root => h.index = 0,
            _ => return None,
        }
        Some(h.pages[h.index].1)
    }
    pub fn remember(&mut self, g: &Group, scroll: usize) {
        let Some(root) = g.current().root() else {
            return;
        };
        let h = self.0.entry((g.id, g.active)).or_default();
        if h.pages.first().is_none_or(|p| p.0 != root) {
            *h = History {
                pages: vec![(root.to_owned(), scroll)],
                index: 0,
            };
        } else {
            h.pages[h.index].1 = scroll;
        }
    }
    pub fn row(&self, g: &Group) -> usize {
        self.0
            .get(&(g.id, g.active))
            .map_or(0, |h| h.pages[h.index].1)
    }
    pub fn retain(&mut self, layout: &Layout) {
        self.0.retain(|&(id, index), h| {
            layout
                .group(id)
                .and_then(|g| g.tabs.get(index))
                .and_then(|t| t.root())
                == h.pages.first().map(|p| p.0.as_path())
        });
    }
    pub fn transfer(&mut self, from: u64, only: Option<usize>, to: u64, at: usize, count: usize) {
        let mut next = HashMap::new();
        for ((id, n), h) in self.0.drain() {
            let key = if id == from && only.is_none_or(|i| i == n) {
                (to, if only.is_some() { at } else { at + n })
            } else if id == from && only.is_some_and(|i| i < n) {
                (id, n - 1)
            } else if id == to && n >= at {
                (id, n + count)
            } else {
                (id, n)
            };
            next.insert(key, h);
        }
        self.0 = next;
    }
    pub fn separate(&mut self, g: &Group, moved: &[(usize, u64)]) {
        let mut next = 0;
        for i in 0..g.tabs.len() {
            let key = if let Some(&(_, id)) = moved.iter().find(|(index, _)| *index == i) {
                (id, 0)
            } else {
                next += 1;
                (g.id, next - 1)
            };
            if let Some(history) = self.0.remove(&(g.id, i)) {
                self.0.insert(key, history);
            }
        }
    }
    pub fn swap(&mut self, id: u64, a: usize, b: usize) {
        let first = self.0.remove(&(id, a));
        if let Some(v) = self.0.remove(&(id, b)) {
            self.0.insert((id, a), v);
        }
        if let Some(v) = first {
            self.0.insert((id, b), v);
        }
    }
}
