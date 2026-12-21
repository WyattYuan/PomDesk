//! Reservations coordinate the UI, native Shell and transfer threads. They
//! are advisory: identity checks and non-overwriting writes remain mandatory.
use super::*;
use crate::transfer::{target_path, Request};
use std::collections::BTreeSet;

pub(super) enum Scope {
    // Undo and journal recovery discover their paths on the transfer worker.
    All,
    // Opening a folder or creating a child only needs the parent to stay
    // in place. Operations on other children are independent.
    Container(String),
    Paths(BTreeSet<String>),
}

fn contains_parent(keys: &BTreeSet<String>, path: &str) -> bool {
    keys.contains(path)
        || path
            .match_indices('\\')
            .any(|(i, _)| keys.contains(&path[..i]))
}

impl Scope {
    pub(super) fn container(path: &Path) -> Self {
        lexical_path_key(path).map_or(Self::All, Self::Container)
    }
    pub(super) fn paths<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Self {
        match paths.into_iter().map(lexical_path_key).collect() {
            Some(keys) => Self::Paths(keys),
            None => Self::All,
        }
    }

    pub(super) fn transfers(requests: &[Request]) -> Self {
        let mut keys = BTreeSet::new();
        for request in requests {
            let (Some(from), Some(to)) = (
                lexical_path_key(&request.source),
                lexical_path_key(&target_path(request)),
            ) else {
                return Self::All;
            };
            keys.extend([from, to]);
        }
        Self::Paths(keys)
    }

    pub(super) fn overlaps(&self, other: &Self) -> bool {
        let (a, b) = match (self, other) {
            (Self::All, _) | (_, Self::All) => return true,
            (Self::Container(a), Self::Container(b)) => return a == b,
            (Self::Container(path), Self::Paths(keys))
            | (Self::Paths(keys), Self::Container(path)) => return contains_parent(keys, path),
            (Self::Paths(a), Self::Paths(b)) => (a, b),
        };
        // Check whole components in both directions without comparing every
        // pair of items in two large selections.
        let (small, large) = if a.len() < b.len() { (a, b) } else { (b, a) };
        small.iter().any(|key| {
            if contains_parent(large, key) {
                return true;
            }
            let prefix = format!("{key}\\");
            large
                .range::<str, _>((
                    std::ops::Bound::Included(prefix.as_str()),
                    std::ops::Bound::Unbounded,
                ))
                .next()
                .is_some_and(|p| p.starts_with(&prefix))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::Action as FileAction;
    #[test]
    fn reservations_cover_sources_destinations_and_whole_subtrees() {
        let pending = Scope::transfers(&[Request {
            source: r"C:\Desk\Project".into(),
            destination: r"F:\Backup".into(),
            action: FileAction::Copy,
        }]);
        for name in [
            r"c:\desk\PROJECT",
            r"F:\Backup",
            r"\\?\F:\backup\project\a.txt",
            r"C:\Desk\project\one",
        ] {
            let next = Scope::paths([Path::new(name)]);
            assert!(pending.overlaps(&next) && next.overlaps(&pending), "{name}");
        }
        for name in [
            r"C:\Desk\Projects",
            r"F:\Backup\other",
            r"C:\Elsewhere\Project",
        ] {
            assert!(
                !pending.overlaps(&Scope::paths([Path::new(name)])),
                "{name}"
            );
        }
        assert!(pending.overlaps(&Scope::All));
        assert!(!pending.overlaps(&Scope::container(Path::new(r"F:\Backup"))));
        assert!(pending.overlaps(&Scope::container(Path::new(r"C:\Desk\project\src"))));
    }
}
