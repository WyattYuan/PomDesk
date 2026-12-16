//! Bind a selection to the objects the user selected, including their parent
//! directories. Never replace an existing binding when repainting or sorting.
use super::*;
use crate::transfer::Origins;
use std::{
    io,
    sync::{Arc, OnceLock},
};

type Snapshot = Arc<OnceLock<io::Result<Origins>>>;

fn changed() -> io::Error {
    io::Error::other("文件或所在目录已更换，或无法确认原项目。已取消操作，请重新选择。")
}

fn verify(snapshot: &Snapshot, paths: &[PathBuf]) -> io::Result<()> {
    match snapshot.get() {
        Some(Ok(origins)) => origins.verify(paths).map_err(|_| changed()),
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
    snapshot: Snapshot,
}

impl Edit {
    pub fn verify(&self) -> io::Result<()> {
        verify(&self.snapshot, std::slice::from_ref(&self.path))
    }
}

#[derive(Default, Clone)]
pub(super) struct Selection {
    bound: HashMap<PathBuf, Snapshot>,
}

impl Selection {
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

    fn verify(&self, paths: &[PathBuf]) -> io::Result<()> {
        // One verification per batch so shared parent directories are opened
        // once, even when many entries were added by one Shift click.
        let mut batches = HashMap::new();
        for path in paths {
            let snapshot = self.bound.get(path).ok_or_else(changed)?;
            let (_, subset) = batches
                .entry(Arc::as_ptr(snapshot))
                .or_insert_with(|| (snapshot, Vec::new()));
            subset.push(path.clone());
        }
        for (snapshot, subset) in batches.into_values() {
            verify(snapshot, &subset)?;
        }
        Ok(())
    }

    pub(super) fn edit(&self, path: PathBuf) -> io::Result<Edit> {
        let snapshot = self.bound.get(&path).ok_or_else(changed)?.clone();
        let edit = Edit { path, snapshot };
        edit.verify()?;
        Ok(edit)
    }
}

impl FileView {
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

    pub unsafe fn verify_selection(&self, paths: &[PathBuf]) -> io::Result<()> {
        let result = self.selection.borrow().verify(paths);
        if result
            .as_ref()
            .is_err_and(|e| e.kind() != io::ErrorKind::WouldBlock)
        {
            self.clear();
        }
        result
    }

    pub fn edit_proof(&self, path: PathBuf) -> io::Result<Edit> {
        self.selection.borrow().edit(path)
    }

    pub(super) unsafe fn recheck(&self) {
        if self.read_only.get() {
            return;
        }
        let paths: Vec<_> = self.selection.borrow().bound.keys().cloned().collect();
        if let Err(error) = self.verify_selection(&paths) {
            if error.kind() != io::ErrorKind::WouldBlock {
                self.edit.take();
                send(self.hwnd(), LVM_CANCELEDITLABEL, 0, 0);
                self.push(Event::SelectionError(error.to_string()));
            }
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
