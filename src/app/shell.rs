//! Background operations for native Shell commands. Only values travel across
//! the boundary. COM objects and HWND owners are created and used on one STA.
mod worker;

use super::{activity::Scope, *};
use crate::{
    file_menu, native,
    transfer::{Directory, Origins},
};
use std::{fs, io};
use worker::Worker;

const MAX_WORKERS: usize = 3;
pub(super) const IN_USE: &str = "所选项目正在进行其他文件操作，请稍后再试。";

#[derive(Default)]
pub(super) struct Pool {
    workers: Vec<Worker>,
    outbound: Vec<(Scope, crate::ole::Flight)>,
}

impl Pool {
    pub(super) fn busy(&self) -> bool {
        self.workers.iter().any(|w| w.pending.is_some())
            || self.outbound.iter().any(|(_, f)| f.active())
    }

    pub(super) fn overlaps(&self, scope: &Scope) -> bool {
        self.workers
            .iter()
            .filter_map(|w| w.pending.as_ref())
            .any(|s| s.overlaps(scope))
            || self
                .outbound
                .iter()
                .any(|(s, f)| f.active() && s.overlaps(scope))
    }

    pub(super) fn track(&mut self, scope: Scope, flight: crate::ole::Flight) {
        if flight.active() {
            self.outbound.push((scope, flight));
        }
    }

    fn submit(&mut self, hub: HWND, scope: Scope, job: Work) -> Result<()> {
        self.workers.retain(Worker::alive);
        let slot = match self.workers.iter().position(|w| w.pending.is_none()) {
            Some(i) => i,
            None if self.workers.len() < MAX_WORKERS => {
                self.workers.push(Worker::start(hub)?);
                self.workers.len() - 1
            }
            None => {
                return Err(Error::new(
                    HRESULT::from_win32(ERROR_BUSY.0),
                    "已有多项系统文件操作，请稍后再试。",
                ))
            }
        };
        self.workers[slot].submit(scope, job)
    }
}

pub(super) enum Work {
    Rename {
        edit: native::Edit,
        name: String,
        isolated: bool,
    },
    Delete(Vec<PathBuf>, Origins, bool),
    Menu(u64, Vec<PathBuf>, Origins, Point, bool),
    NewFolder {
        id: u64,
        tab: usize,
        dir: PathBuf,
        expected: Option<crate::transfer::Identity>,
        epoch: u64,
    },
    Properties(Vec<PathBuf>, Point),
    Open(PathBuf),
    Reveal(PathBuf),
    #[cfg(test)]
    Probe(PathBuf, Box<dyn FnOnce(HWND) + Send>),
}

enum Change {
    None,
    Renamed(PathBuf, PathBuf),
    Removed {
        missing: HashSet<String>,
        changed: bool,
        error: Option<String>,
    },
    Created(u64, usize, PathBuf, u64),
    Edit(u64, PathBuf, Origins),
}
type Reply = std::result::Result<Change, String>;

fn verify(origins: &Origins, paths: &[PathBuf]) -> Result<()> {
    origins
        .verify(paths)
        .map_err(|e| Error::new(E_FAIL, format!("无法核对原项目，操作已取消。{e}")))
}

fn removed(paths: &[PathBuf], origins: &Origins, changed: bool, error: Option<String>) -> Change {
    // Cancellation can leave a partially completed selection. Access denied
    // or an unavailable drive is not evidence of a successful deletion.
    let mut parents = HashMap::new();
    let missing = paths
        .iter()
        .filter(|p| fs::symlink_metadata(p).is_err_and(|e| e.kind() == io::ErrorKind::NotFound))
        .filter(|p| {
            p.parent().is_some_and(|dir| {
                parents
                    .entry(dir.to_owned())
                    .or_insert_with(|| Directory::lock(dir, false).ok().map(|d| d.id()))
                    .is_some_and(|id| origins.parent_matches(p, id))
            })
        })
        .filter_map(|p| lexical_path_key(p))
        .collect();
    Change::Removed {
        missing,
        changed,
        error,
    }
}

fn create_folder(dir: &Path, expected: Option<crate::transfer::Identity>) -> io::Result<PathBuf> {
    let guard = Directory::lock(dir, false)?;
    if expected.is_some_and(|id| id != guard.id()) {
        return Err(io::Error::other("目标目录已更换，请刷新后重试。"));
    }
    for n in 1..10000 {
        let path = dir.join(if n == 1 {
            "新建文件夹".to_owned()
        } else {
            format!("新建文件夹 ({n})")
        });
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("没有可用的文件夹名称。"))
}

impl Work {
    fn scope(&self) -> Scope {
        match self {
            Self::Rename { edit, name, .. } => {
                Scope::paths([edit.path.as_path(), &edit.path.with_file_name(name)])
            }
            Self::Delete(paths, ..) | Self::Menu(_, paths, ..) | Self::Properties(paths, _) => {
                Scope::paths(paths.iter().map(PathBuf::as_path))
            }
            Self::NewFolder { dir, .. } | Self::Open(dir) | Self::Reveal(dir) => {
                Scope::container(dir)
            }
            #[cfg(test)]
            Self::Probe(path, _) => Scope::paths([path.as_path()]),
        }
    }

    unsafe fn run(self, owner: HWND) -> Reply {
        match self {
            Self::Rename {
                edit,
                name,
                isolated,
            } => {
                let path = edit.path;
                let check = || verify(&edit.origins, std::slice::from_ref(&path));
                check().map_err(|e| e.to_string())?;
                match file_menu::rename(owner, &path, name, isolated, check) {
                    Ok(Some(to)) => return Ok(Change::Renamed(path, to)),
                    Ok(None) => {}
                    Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {}
                    Err(e) => return Err(format!("无法重命名。{e}")),
                }
            }
            Self::Delete(paths, origins, permanent) => {
                let check = || verify(&origins, &paths);
                check().map_err(|e| e.to_string())?;
                let error = file_menu::delete(owner, &paths, permanent, check)
                    .err()
                    .filter(|e| e.code() != HRESULT::from_win32(ERROR_CANCELLED.0))
                    .map(|e| format!("无法删除所选项目。{e}"));
                return Ok(removed(&paths, &origins, false, error));
            }
            Self::Menu(id, paths, origins, point, extended) => {
                let check = || verify(&origins, &paths);
                check().map_err(|e| e.to_string())?;
                match file_menu::show(owner, &paths, point, extended, check) {
                    Ok(file_menu::Outcome::Rename) if paths.len() == 1 => {
                        return Ok(Change::Edit(id, paths[0].clone(), origins))
                    }
                    Ok(file_menu::Outcome::Invoked { changed }) => {
                        return Ok(removed(&paths, &origins, changed, None))
                    }
                    Err(e) => return Err(format!("无法完成系统菜单操作。{e}")),
                    _ => {}
                }
            }
            Self::NewFolder {
                id,
                tab,
                dir,
                expected,
                epoch,
            } => {
                return create_folder(&dir, expected)
                    .map(|path| Change::Created(id, tab, path, epoch))
                    .map_err(|e| format!("无法新建文件夹。{e}"));
            }
            Self::Properties(paths, point) => file_menu::properties(owner, &paths, point)
                .map_err(|e| format!("无法打开属性。{e}"))?,
            Self::Open(path) => ui::open(owner, &path),
            Self::Reveal(path) => {
                file_menu::reveal(&path).map_err(|e| format!("无法打开所在位置。{e}"))?
            }
            #[cfg(test)]
            Self::Probe(_, run) => run(owner),
        }
        Ok(Change::None)
    }
}

impl Desk {
    pub(super) unsafe fn request_exit(&mut self) {
        if self.files.shell.busy() {
            self.report("系统文件操作正在进行，请完成或取消后再退出。");
        } else {
            self.exit = true;
        }
    }

    pub(super) unsafe fn shell_work(&mut self, job: Work) {
        let scope = job.scope();
        if self.files.overlaps(&scope) {
            self.report(IN_USE);
        } else if let Err(error) = self.files.shell.submit(self.hub, scope, job) {
            self.report(&format!("无法开始系统文件操作。{error}"));
        }
    }

    pub(super) unsafe fn shell_done(&mut self) -> Result<()> {
        let outbound = &mut self.files.shell.outbound;
        let before = outbound.len();
        outbound.retain(|(_, f)| f.active());
        if outbound.len() != before {
            self.sync_catalog(true);
            self.request_render();
        }
        while let Some(reply) = self.files.shell.workers.iter_mut().find_map(Worker::take) {
            match reply {
                Err(message) => self.report(&message),
                Ok(Change::None) => {}
                Ok(Change::Edit(id, path, proof)) => {
                    // The user may have switched tabs, changed selection or
                    // closed the source box while the menu was open.
                    if let Some(panel) = self.panels.get(&id) {
                        let files = panel.files();
                        if let Some(index) = files
                            .focused()
                            .filter(|&index| self.path(id, index).as_ref() == Some(&path))
                        {
                            if files
                                .selection_origins(&[path])
                                .is_ok_and(|ids| ids == proof)
                            {
                                self.start_edit(id, index)?;
                            }
                        }
                    }
                }
                Ok(Change::Renamed(from, to)) => {
                    self.mark_shell_change();
                    self.renamed_item(&from, &to);
                    self.request_render();
                }
                Ok(Change::Removed {
                    missing,
                    changed,
                    error,
                }) => {
                    if let Some(message) = error {
                        self.report(&message);
                    }
                    if !missing.is_empty() || changed {
                        self.removed_items(&missing);
                        self.mark_shell_change();
                        self.sync_catalog(true);
                        self.request_render();
                    }
                }
                Ok(Change::Created(id, tab, path, epoch)) => {
                    self.mark_shell_change();
                    if self.input_epoch == epoch {
                        self.folder_created(id, tab, path);
                    }
                    self.sync_catalog(true);
                    self.request_render();
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_items_require_the_original_volume_and_parent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("mounted");
        fs::create_dir(&root).unwrap();
        let paths = [root.join("one"), root.join("two")];
        for path in &paths {
            fs::write(path, b"test").unwrap();
        }
        let proof = Origins::capture(&paths).unwrap();
        let missing = || match removed(&paths, &proof, false, None) {
            Change::Removed { missing, .. } => missing,
            _ => unreachable!(),
        };
        fs::remove_file(&paths[0]).unwrap();
        assert_eq!(
            missing(),
            HashSet::from([lexical_path_key(&paths[0]).unwrap()])
        );
        fs::rename(&root, dir.path().join("detached")).unwrap();
        assert!(missing().is_empty());
        fs::create_dir(&root).unwrap();
        assert!(missing().is_empty());
    }
}
