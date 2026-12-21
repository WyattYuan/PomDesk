//! Bind a selection to the objects the user selected, including their parent
//! directories. Never replace an existing binding when repainting or sorting.
use super::*;
use crate::transfer::Origins;
use std::{
    io,
    sync::{mpsc, Arc, OnceLock},
};

type Snapshot = Arc<OnceLock<io::Result<Origins>>>;

fn changed() -> io::Error {
    io::Error::other("文件或所在目录已更换，或无法确认原项目。已取消操作，请重新选择。")
}

fn ready(snapshot: &Snapshot) -> io::Result<&Origins> {
    match snapshot.get() {
        Some(Ok(origins)) => Ok(origins),
        Some(Err(_)) => Err(changed()),
        None => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "正在核对所选文件，请稍后再试。",
        )),
    }
}

// An edit may outlive the selection, including focus changes while closing
// the edit control. The delayed Shell operation must keep the original proof.
pub struct Edit {
    pub path: PathBuf,
    pub origins: Origins,
}

#[derive(Default, Clone)]
pub(super) struct Selection {
    bound: HashMap<PathBuf, Snapshot>,
}

pub(super) struct Check {
    result: mpsc::Receiver<Option<Selection>>,
    repeat: bool,
}

impl Selection {
    fn same_bindings(&self, other: &Self) -> bool {
        self.bound.len() == other.bound.len()
            && self.bound.iter().all(|(path, snapshot)| {
                other
                    .bound
                    .get(path)
                    .is_some_and(|v| Arc::ptr_eq(snapshot, v))
            })
    }

    fn include(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let snapshot = Snapshot::default();
        for path in &paths {
            self.bound.insert(path.clone(), snapshot.clone());
        }
        if paths.len() <= 32 {
            let _ = snapshot.set(Origins::capture(&paths));
            return;
        }
        // Ctrl+A and range selection can involve thousands of files. Notice
        // directory changes that occur while a bulk capture is still pending.
        let parents: HashSet<_> = paths.iter().filter_map(|p| p.parent()).collect();
        let stamps = parents
            .into_iter()
            .map(|dir| {
                (
                    dir.to_owned(),
                    std::fs::metadata(dir).and_then(|m| m.modified()),
                )
            })
            .collect::<Vec<_>>();
        let pending = Arc::downgrade(&snapshot);
        let result = std::thread::Builder::new()
            .name("selection".into())
            .spawn(move || {
                if pending.strong_count() == 0 {
                    return;
                }
                let result = Origins::capture(&paths).and_then(|origins| {
                    for (dir, before) in stamps {
                        if before? != std::fs::metadata(dir)?.modified()? {
                            return Err(changed());
                        }
                    }
                    Ok(origins)
                });
                if let Some(snapshot) = pending.upgrade() {
                    let _ = snapshot.set(result);
                }
            });
        if let Err(e) = result {
            let _ = snapshot.set(Err(e));
        }
    }

    fn origins(&self, paths: &[PathBuf]) -> io::Result<Origins> {
        let mut origins = Origins::default();
        for path in paths {
            let snapshot = self.bound.get(path).ok_or_else(changed)?;
            origins.include_selected(path, ready(snapshot)?)?;
        }
        Ok(origins)
    }

    pub(super) fn edit(&self, path: PathBuf) -> io::Result<Edit> {
        let origins = self.origins(std::slice::from_ref(&path))?;
        Ok(Edit { path, origins })
    }
}

impl FileView {
    #[cfg(test)]
    pub unsafe fn pump_selection_checks(&self) -> bool {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, Some(self.hwnd()), CHECKED, CHECKED, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
        self.checking.borrow().is_some()
    }

    pub(super) fn state_changed(&self, from: i32, to: i32, old: u32, new: u32) {
        let mask = LVIS_SELECTED.0 | LVIS_FOCUSED.0;
        if self.restoring.get() || self.read_only.get() || (old ^ new) & mask == 0 {
            return;
        }
        let data = self.data.borrow();
        let mut selection = self.selection.borrow_mut();
        if from < 0 && new & mask == 0 {
            selection.bound.clear();
            return;
        }
        let count = data.projection.len();
        let end = if to < 0 {
            count
        } else {
            count.min(to as usize + 1)
        };
        let mut added = Vec::new();
        for slot in from.max(0) as usize..end {
            let Some(index) = data.projection.file(slot) else {
                continue;
            };
            let path = &data.paths[index];
            if new & mask == 0 {
                selection.bound.remove(path);
            } else if !selection.bound.contains_key(path) {
                added.push(path.clone());
            }
        }
        selection.include(added);
    }

    pub fn selection_origins(&self, paths: &[PathBuf]) -> io::Result<Origins> {
        self.selection.borrow().origins(paths)
    }

    pub fn edit_proof(&self, path: PathBuf) -> io::Result<Edit> {
        self.selection.borrow().edit(path)
    }

    pub(super) unsafe fn recheck(&self) {
        // Catalog refreshes can arrive in bursts during a long transfer. Do
        // not reopen selected files in the paint path. Coalesce each view's
        // refreshes and ignore replies for a superseded selection.
        if self.read_only.get() || self.selection.borrow().bound.is_empty() {
            return;
        }
        let mut check = self.checking.borrow_mut();
        if let Some(current) = check.as_mut() {
            current.repeat = true;
            return;
        }
        let selected = self.selection.borrow().clone();
        let (tx, result) = mpsc::channel();
        let hwnd = self.hwnd().0 as isize;
        let started = std::thread::Builder::new()
            .name("selection-check".into())
            .spawn(move || {
                let paths: Vec<_> = selected.bound.keys().cloned().collect();
                let stale = selected
                    .origins(&paths)
                    .and_then(|ids| ids.verify(&paths))
                    .is_err_and(|e| e.kind() != io::ErrorKind::WouldBlock);
                if tx.send(stale.then_some(selected)).is_ok() {
                    let _ = PostMessageW(Some(HWND(hwnd as _)), CHECKED, WPARAM(0), LPARAM(0));
                }
            });
        if started.is_ok() {
            *check = Some(Check {
                result,
                repeat: false,
            });
        }
    }

    pub(super) unsafe fn checked(&self) {
        let Some(check) = self.checking.take() else {
            return;
        };
        match check.result.try_recv() {
            Ok(Some(old)) if old.same_bindings(&self.selection.borrow()) => {
                self.edit.take();
                send(self.hwnd(), LVM_CANCELEDITLABEL, 0, 0);
                self.clear();
                self.push(Event::SelectionError(changed().to_string()));
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.checking.replace(Some(check));
            }
            _ if check.repeat => self.recheck(),
            _ => {}
        }
    }

    pub(super) fn keep_selection(&self, paths: &[PathBuf]) {
        if self.selection.borrow().bound.is_empty() {
            return;
        }
        let visible: HashSet<_> = paths.iter().collect();
        self.selection
            .borrow_mut()
            .bound
            .retain(|path, _| visible.contains(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn bulk_selection_keeps_original_ids_across_multiple_batches() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..128)
            .map(|i| dir.path().join(format!("file-{i}.txt")))
            .collect();
        for p in &paths {
            std::fs::write(p, b"sample").unwrap();
        }
        let mut selection = Selection::default();
        selection.include(paths[..64].to_owned());
        selection.include(paths[64..].to_owned());
        let deadline = Instant::now() + Duration::from_secs(10);
        let ids = loop {
            match selection.origins(&paths) {
                Ok(ids) => break ids,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => panic!("{e}"),
            }
        };
        ids.verify(&paths).unwrap();
        let old = selection.clone();
        std::fs::rename(&paths[3], dir.path().join("saved")).unwrap();
        std::fs::write(&paths[3], b"replacement").unwrap();
        assert!(selection.origins(&paths).unwrap().verify(&paths).is_err());
        assert!(old.same_bindings(&selection));
        selection.bound.remove(&paths[3]);
        selection.include(vec![paths[3].clone()]);
        assert!(!old.same_bindings(&selection));
        selection.origins(&paths).unwrap().verify(&paths).unwrap();
    }
}
