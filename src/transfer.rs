//! Synchronous file operations for the transfer worker. One execute call is one
//! undo unit. Recovery reconciles durable intents and never replays a deletion.

#[path = "transfer/journal.rs"]
mod journal;
#[path = "transfer/tree.rs"]
mod tree;
#[path = "transfer/win.rs"]
mod win;

#[cfg(test)]
#[path = "transfer/tests.rs"]
mod tests;

use journal::{Journal, Plan, Record, State};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Write},
    path::{Component, Path, PathBuf, Prefix},
    sync::atomic::{AtomicBool, Ordering},
};
pub(crate) use tree::Directory;
use tree::{exists, parent, validate, Access, Stamp, Tree};
pub(crate) use win::{identity, Identity};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Move,
    Copy,
    Link,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    KeepBoth,
    Skip,
    Cancel,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub action: Action,
}

/// A short-lived identity snapshot for the interval between selection and
/// asynchronous dispatch. No open handles are carried across the UI boundary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Origins {
    sources: HashMap<PathBuf, (Identity, Identity)>,
    directories: HashMap<PathBuf, Identity>,
}

impl Origins {
    pub fn capture(paths: &[PathBuf]) -> io::Result<Self> {
        let mut origins = Self::default();
        origins.capture_sources(paths)?;
        Ok(origins)
    }

    fn capture_sources(&mut self, paths: &[PathBuf]) -> io::Result<()> {
        let mut parents = HashMap::new();
        let mut ids = HashMap::with_capacity(paths.len());
        for path in paths {
            validate(path)?;
            let folder = parent(path)?;
            let dir = match parents.entry(folder) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(Directory::lock(folder, false)?)
                }
            };
            let id = identity(&win::open(path, true, false)?)?;
            ids.insert(path.clone(), (dir.id(), id));
        }
        self.sources = ids;
        Ok(())
    }

    pub fn verify(&self, paths: &[PathBuf]) -> io::Result<()> {
        let current = Self::capture(paths)?;
        if current
            .sources
            .iter()
            .any(|(path, pair)| self.sources.get(path) != Some(pair))
        {
            return Err(io::Error::other("所选文件或上级目录已更换，请重新选择。"));
        }
        Ok(())
    }

    /// Preserve the original source and parent IDs across multiple selection
    /// batches. Never recapture a replacement at the time of dispatch.
    pub(crate) fn include_selected(&mut self, path: &Path, original: &Self) -> io::Result<()> {
        let ids = original
            .sources
            .get(path)
            .ok_or_else(|| io::Error::other("找不到原始选择记录。"))?;
        self.sources.insert(path.to_owned(), *ids);
        Ok(())
    }

    pub(crate) fn parent_matches(&self, path: &Path, parent: Identity) -> bool {
        self.sources.get(path).is_some_and(|pair| pair.0 == parent)
    }

    /// The worker held the desktop directory while reading the file IDs.
    /// No need to reopen every item on the UI thread. The transfer worker
    /// locks both paths and checks both identities again in start().
    pub(crate) fn include_scanned(
        &mut self,
        path: &Path,
        parent: Identity,
        file: Identity,
    ) -> io::Result<()> {
        validate(path)?;
        self.sources.insert(path.to_owned(), (parent, file));
        Ok(())
    }

    pub fn pin_directory(&mut self, path: &Path) -> io::Result<()> {
        let id = Directory::lock(path, false)?.id();
        self.expect_directory(path, id)
    }

    pub(crate) fn expect_directory(&mut self, path: &Path, id: Identity) -> io::Result<()> {
        let original = self.directories.entry(path.to_owned()).or_insert(id);
        if *original != id {
            return Err(io::Error::other("预览后目标目录已替换，请重新预览"));
        }
        Ok(())
    }

    pub(crate) fn has_directory(&self, path: &Path) -> bool {
        self.directories.contains_key(path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Done,
    Unchanged,
    Skipped,
    Cancelled,
    Failed,
    Incomplete,
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub source: PathBuf,
    pub target: PathBuf,
    pub action: Action,
    pub status: Status,
    pub message: String,
}

impl Outcome {
    fn new(source: &Path, target: PathBuf, action: Action) -> Self {
        Self {
            source: source.to_owned(),
            target,
            action,
            status: Status::Failed,
            message: String::new(),
        }
    }

    fn report(&mut self, status: Status, message: impl Into<String>) {
        self.status = status;
        self.message = message.into();
    }

    fn error(&mut self, e: io::Error) {
        let status = if self.status == Status::Incomplete {
            Status::Incomplete
        } else if e.kind() == io::ErrorKind::Interrupted {
            Status::Cancelled
        } else {
            Status::Failed
        };
        self.report(status, e.to_string());
    }
}

pub fn target_path(request: &Request) -> PathBuf {
    let mut name = request.source.file_name().unwrap_or_default().to_owned();
    if request.action == Action::Link
        && !request
            .source
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
    {
        name.push(".lnk");
    }
    request.destination.join(name)
}

pub fn same_volume(source: &Path, destination: &Path) -> bool {
    // Hover runs on the window thread. Never walk a remote destination here.
    // Mounted folders are reparse points, rejected when the worker locks both
    // parent chains and checks their actual volume IDs.
    let drive = |path: &Path| -> Option<u8> {
        let Component::Prefix(prefix) = path.components().next()? else {
            return None;
        };
        match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                Some(letter.to_ascii_uppercase())
            }
            _ => None,
        }
    };
    matches!((drive(source), drive(destination)), (Some(a), Some(b)) if a == b)
}

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "已取消"));
    }
    Ok(())
}

fn choose(
    out: &mut Outcome,
    directory: bool,
    conflict: Conflict,
    cancel: &AtomicBool,
) -> io::Result<bool> {
    if !exists(&out.target)? {
        return Ok(true);
    }
    match conflict {
        Conflict::Skip => out.report(Status::Skipped, "已跳过同名项目"),
        Conflict::Cancel => out.report(Status::Cancelled, "遇到同名项目，已取消"),
        Conflict::KeepBoth => {
            let name = out.target.file_name().unwrap();
            let stem = if directory {
                name
            } else {
                out.target.file_stem().unwrap_or(name)
            };
            for index in 2..=100_000 {
                check_cancel(cancel)?;
                let mut candidate = stem.to_owned();
                candidate.push(format!(" ({index})"));
                if !directory {
                    if let Some(ext) = out.target.extension() {
                        candidate.push(".");
                        candidate.push(ext);
                    }
                }
                let path = out.target.with_file_name(candidate);
                if !exists(&path)? {
                    out.target = path;
                    return Ok(true);
                }
            }
            return Err(io::Error::other("找不到可用的文件名"));
        }
    }
    Ok(false)
}

#[cfg(test)]
pub fn execute(
    journal: &Path,
    requests: &[Request],
    conflict: Conflict,
    cancel: &AtomicBool,
) -> Vec<Outcome> {
    execute_batch(journal, requests, conflict, cancel, None, false)
}

pub fn execute_checked(
    journal: &Path,
    requests: &[Request],
    conflict: Conflict,
    cancel: &AtomicBool,
    origins: &Origins,
) -> Vec<Outcome> {
    execute_batch(journal, requests, conflict, cancel, Some(origins), false)
}

pub fn execute_plan(
    journal: &Path,
    requests: &[Request],
    cancel: &AtomicBool,
    origins: &Origins,
) -> Vec<Outcome> {
    execute_batch(
        journal,
        requests,
        Conflict::Skip,
        cancel,
        Some(origins),
        true,
    )
}

fn execute_batch(
    journal: &Path,
    requests: &[Request],
    conflict: Conflict,
    cancel: &AtomicBool,
    origins: Option<&Origins>,
    stop_on_error: bool,
) -> Vec<Outcome> {
    if requests.is_empty() {
        return Vec::new();
    }
    let batch = Journal::open(journal).and_then(|j| Ok((j.next_batch()?, j)));
    let mut cancelled = false;
    requests
        .iter()
        .enumerate()
        .map(|(index, req)| {
            let mut out = Outcome::new(&req.source, target_path(req), req.action);
            if cancelled || cancel.load(Ordering::Relaxed) {
                out.report(Status::Cancelled, "已取消");
            } else {
                match &batch {
                    Ok((id, journal)) => {
                        if let Err(e) = start(
                            journal,
                            journal.path(*id, index),
                            &mut out,
                            conflict,
                            cancel,
                            origins,
                        ) {
                            out.error(e);
                        }
                    }
                    Err(e) => out.report(Status::Failed, format!("无法写入传输记录，{e}")),
                }
            }
            cancelled |=
                out.status == Status::Cancelled || (stop_on_error && out.status != Status::Done);
            out
        })
        .collect()
}

fn start(
    journal: &Journal,
    path: PathBuf,
    out: &mut Outcome,
    conflict: Conflict,
    cancel: &AtomicBool,
    origins: Option<&Origins>,
) -> io::Result<()> {
    validate(&out.source)?;
    validate(&out.target)?;
    let from = Directory::lock(parent(&out.source)?, false)?;
    let destination = parent(&out.target)?;
    let to = Directory::lock(destination, false)?;
    let file = win::open(&out.source, true, false)?;
    let source_id = identity(&file)?;
    if let Some(ids) = origins {
        if ids.sources.get(&out.source) != Some(&(from.id(), source_id)) {
            return Err(io::Error::other(
                "选中后源项目或其所在目录已替换，已停止操作",
            ));
        }
        if ids
            .directories
            .get(destination)
            .is_some_and(|id| *id != to.id())
        {
            return Err(io::Error::other("预览后目标目录已替换，已停止操作"));
        }
    }
    let directory = file.metadata()?.is_dir();
    if from.contains(journal.dir.id())
        || to.contains(journal.dir.id())
        || journal.dir.contains(source_id)
    {
        return Err(io::Error::other("不能传输记录目录或其中的文件"));
    }
    if to.contains(source_id) {
        return Err(io::Error::other("不能将目录传输到自身或其子目录"));
    }
    if out.action == Action::Move && from.id() == to.id() {
        out.report(Status::Unchanged, "项目已在此目录");
        return Ok(());
    }
    if !choose(
        out,
        directory && out.action != Action::Link,
        conflict,
        cancel,
    )? {
        return Ok(());
    }
    let plan = Plan {
        source: out.source.clone(),
        target: out.target.clone(),
        action: out.action,
        source_id,
        from: from.id(),
        to: to.id(),
    };
    drop(file);
    let mut record = Record::begin(path, plan.clone())?;
    run(&mut record, out, &plan, None, cancel)
}

fn run(
    record: &mut Record,
    out: &mut Outcome,
    plan: &Plan,
    undo: Option<Stamp>,
    cancel: &AtomicBool,
) -> io::Result<()> {
    let stage = record.stage_path(plan);
    let result = transfer(record, out, plan, undo, &stage, cancel);
    match result {
        Ok(stamp) => {
            record.complete(plan, stamp, undo.is_some())?;
            out.report(
                Status::Done,
                if undo.is_some() {
                    "已撤销"
                } else {
                    "已完成"
                },
            );
            Ok(())
        }
        Err(e) if out.status == Status::Incomplete => {
            out.report(
                Status::Incomplete,
                format!("目标已写入，原位置尚未确认，请检查两端，{e}"),
            );
            Ok(())
        }
        Err(e) if exists(&stage).unwrap_or(true) => {
            out.report(
                Status::Incomplete,
                format!("已保留原件，请检查 {}，{e}", stage.display()),
            );
            Ok(())
        }
        Err(e) => {
            record.abort()?;
            check_cancel(cancel)?;
            Err(e)
        }
    }
}

fn check_stamp(actual: Stamp, expected: Stamp) -> io::Result<()> {
    if actual != expected {
        return Err(io::Error::other("项目已替换或内容发生变化，已停止操作"));
    }
    Ok(())
}

fn transfer(
    record: &mut Record,
    out: &mut Outcome,
    plan: &Plan,
    undo: Option<Stamp>,
    stage: &Path,
    cancel: &AtomicBool,
) -> io::Result<Stamp> {
    check_cancel(cancel)?;
    let mut remove_source = None;
    let publish = if plan.action == Action::Link {
        let file = win::open(&plan.source, true, false)?;
        if identity(&file)? != plan.source_id {
            return Err(io::Error::other("源项目已替换"));
        }
        let bytes = win::shortcut(&plan.source)?;
        let mut link = File::create_new(stage)?;
        link.write_all(&bytes)?;
        link.sync_all()?;
        drop(link);
        let tree = Tree::read(stage, Access::Rename, cancel)?;
        if std::fs::read(stage)? != bytes {
            return Err(io::Error::other("快捷方式校验失败"));
        }
        tree
    } else {
        let access = match plan.action {
            Action::Move if plan.from.volume == plan.to.volume => Access::Rename,
            Action::Move => Access::Remove,
            _ => Access::Read,
        };
        let source = Tree::read(&plan.source, access, cancel)?;
        if source.stamp.id != plan.source_id {
            return Err(io::Error::other("源项目已替换"));
        }
        if let Some(expected) = undo {
            check_stamp(source.stamp, expected)?;
        }
        if access == Access::Rename {
            source
        } else {
            source.copy(stage, access == Access::Remove, cancel)?;
            let tree = Tree::read(stage, Access::Rename, cancel)?;
            if tree.stamp.contents != source.stamp.contents {
                return Err(io::Error::other("复制结果与源项目不一致"));
            }
            if access == Access::Remove {
                remove_source = Some(source);
            }
            tree
        }
    };
    let stamp = publish.stamp;
    record.prepare(stamp)?;
    check_cancel(cancel)?;
    publish.publish(&plan.target)?;
    out.status = Status::Incomplete;
    if let Some(source) = remove_source {
        let target = Tree::read(&plan.target, Access::Read, cancel)?;
        check_stamp(target.stamp, stamp)?;
        check_cancel(cancel)?;
        source.remove()?;
        if exists(&plan.source)? {
            return Err(io::Error::other("目标已写入，原路径仍有项目"));
        }
    }
    Ok(stamp)
}

fn lock_parent(path: &Path, expected: Identity) -> io::Result<Directory> {
    validate(path)?;
    let dir = Directory::lock(parent(path)?, false)?;
    if dir.id() != expected {
        return Err(io::Error::other("原目录已替换，已停止操作"));
    }
    Ok(dir)
}

fn undo(
    record: &mut Record,
    stamp: Stamp,
    out: &mut Outcome,
    conflict: Conflict,
    cancel: &AtomicBool,
) -> io::Result<()> {
    let _current = lock_parent(&record.plan.target, record.plan.to)?;
    if record.plan.action == Action::Move {
        let original = lock_parent(&record.plan.source, record.plan.from)?;
        if original.contains(stamp.id) {
            return Err(io::Error::other("原位置已成为项目的子目录"));
        }
        let directory = win::open(&record.plan.target, true, false)?
            .metadata()?
            .is_dir();
        if !choose(out, directory, conflict, cancel)? {
            return Ok(());
        }
        let plan = record.restore(out.target.clone(), stamp);
        record.update(State::Returning {
            stamp,
            target: out.target.clone(),
            ready: None,
        })?;
        run(record, out, &plan, Some(stamp), cancel)
    } else {
        // A copy can become the last surviving version after a later edit or
        // deletion of the original. Keep that version instead of undoing it.
        let _original = if record.plan.action == Action::Copy {
            let parent = lock_parent(&record.plan.source, record.plan.from)?;
            let original = Tree::read(&record.plan.source, Access::Read, cancel)?;
            if original.stamp.id != record.plan.source_id
                || original.stamp.contents != stamp.contents
            {
                return Err(io::Error::other("原件已替换或发生变化，保留副本"));
            }
            Some((parent, original))
        } else {
            None
        };
        let tree = Tree::read(&record.plan.target, Access::Remove, cancel)?;
        check_stamp(tree.stamp, stamp)?;
        check_cancel(cancel)?;
        record.update(State::Removing(stamp))?;
        out.status = Status::Incomplete;
        tree.remove()?;
        if exists(&record.plan.target)? {
            return Err(io::Error::other("撤销后原路径仍有项目"));
        }
        record.update(State::Undone)?;
        out.report(Status::Done, "已撤销");
        Ok(())
    }
}

fn journal_error(path: &Path, error: io::Error) -> Outcome {
    let mut out = Outcome::new(path, path.to_path_buf(), Action::Move);
    out.report(Status::Incomplete, format!("无法读取传输记录，{error}"));
    out
}

pub fn mark_shell_change(path: &Path) -> io::Result<()> {
    if !exists(path)? {
        return Ok(());
    }
    Journal::open(path)?.mark_shell_change()
}

/// Only successful items in the newest outstanding batch are eligible. A
/// failed or skipped undo stays eligible, without repeating successful ones.
pub fn undo_last(journal: &Path, conflict: Conflict, cancel: &AtomicBool) -> Vec<Outcome> {
    read_history(journal, Some(conflict), cancel)
}

/// Reconcile by identity. A partial transfer is evidence for the caller, never
/// permission to resume deleting the source after a restart.
pub fn recover(journal: &Path) -> Vec<Outcome> {
    read_history(journal, None, &AtomicBool::new(false))
}

/// Successful moves awaiting a durable settings commit. An empty item list
/// can still require retiring stale tickets, e.g. after a desktop rename.
#[derive(Debug, Default)]
pub struct Returns {
    pub items: Vec<(PathBuf, Identity)>,
    tickets: Vec<(PathBuf, journal::Delivery)>,
}

impl Returns {
    pub fn is_empty(&self) -> bool {
        self.tickets.is_empty()
    }
}

pub fn pending_returns(path: &Path, desktop: &Path) -> io::Result<Returns> {
    let mut snapshot = Returns::default();
    if !exists(path)? {
        return Ok(snapshot);
    }
    let journal = Journal::open(path)?;
    let mut directory = None;
    for (_, record) in journal.records()? {
        let record = record?;
        if !matches!(record.state, State::Done(_) | State::Undone) {
            continue;
        }
        let Some(ticket) = record.ticket() else {
            continue;
        };
        let delivery = &ticket.1;
        if delivery.target.parent() == Some(desktop) {
            if directory.is_none() {
                directory = Some(Directory::lock(desktop, false)?);
            }
            if directory
                .as_ref()
                .is_some_and(|d| d.id() == delivery.parent)
                && exists(&delivery.target)?
                && identity(&win::open(&delivery.target, true, false)?)? == delivery.id
            {
                snapshot.items.push((delivery.target.clone(), delivery.id));
            }
        }
        snapshot.tickets.push(ticket);
    }
    snapshot.items.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    snapshot.items.dedup();
    Ok(snapshot)
}

pub fn acknowledge_returns(path: &Path, snapshot: Returns) -> io::Result<()> {
    if snapshot.is_empty() || !exists(path)? {
        return Ok(());
    }
    let _journal = Journal::open(path)?;
    for (file, expected) in snapshot.tickets {
        if file.parent() != Some(path) {
            return Err(io::Error::other("归还记录目录不一致"));
        }
        Record::load(file)?.acknowledge(&expected)?;
    }
    Ok(())
}

fn read_history(path: &Path, undo_policy: Option<Conflict>, cancel: &AtomicBool) -> Vec<Outcome> {
    if matches!(exists(path), Ok(false)) {
        return Vec::new();
    }
    let journal = match Journal::open(path) {
        Ok(journal) => journal,
        Err(e) => return vec![journal_error(path, e)],
    };
    let boundary = if undo_policy.is_some() {
        match journal.undo_boundary() {
            Ok(id) => id,
            Err(e) => return vec![journal_error(path, e)],
        }
    } else {
        0
    };
    let records = match journal.records() {
        Ok(records) => records,
        Err(e) => return vec![journal_error(path, e)],
    };
    let mut batch = None;
    let mut results = Vec::new();
    let mut cancelled = false;
    for (id, record) in records {
        if batch.is_some_and(|batch| batch != id) {
            break;
        }
        let mut record = match record {
            Ok(record) => record,
            Err(e) => {
                results.push(journal_error(path, e));
                if undo_policy.is_some() {
                    break;
                }
                continue;
            }
        };
        match (&record.state, undo_policy) {
            (State::Aborted | State::Undone, _) | (State::Done(_), None) => continue,
            (State::Done(stamp), Some(conflict)) => {
                if id <= boundary {
                    let mut out = Outcome::new(
                        &record.plan.target,
                        record.plan.source.clone(),
                        record.plan.action,
                    );
                    out.report(
                        Status::Skipped,
                        "上一次更改由 Windows 处理，请在资源管理器中检查是否可以撤销。",
                    );
                    return vec![out];
                }
                batch = Some(id);
                let stamp = *stamp;
                let mut out = Outcome::new(
                    &record.plan.target,
                    record.plan.source.clone(),
                    record.plan.action,
                );
                if cancelled || cancel.load(Ordering::Relaxed) {
                    out.report(Status::Cancelled, "已取消");
                } else if let Err(e) = undo(&mut record, stamp, &mut out, conflict, cancel) {
                    out.error(e);
                }
                cancelled |= out.status == Status::Cancelled;
                results.push(out);
            }
            _ => {
                let mut out = Outcome::new(
                    &record.plan.source,
                    record.plan.target.clone(),
                    record.plan.action,
                );
                if undo_policy.is_some() {
                    batch = Some(id);
                    out.report(Status::Incomplete, "上次操作未完成，请核实源和目标");
                } else {
                    match reconcile(&mut record) {
                        Ok(()) => continue,
                        Err(e) => out.report(Status::Incomplete, e.to_string()),
                    }
                }
                results.push(out);
            }
        }
    }
    results
}

fn reconcile(record: &mut Record) -> io::Result<()> {
    let cancel = AtomicBool::new(false);
    let (plan, ready, returning) = match record.state.clone() {
        State::Running { ready } => (record.plan.clone(), ready, false),
        State::Returning {
            stamp,
            target,
            ready,
        } => (record.restore(target, stamp), ready, true),
        State::Removing(stamp) => {
            let _target = lock_parent(&record.plan.target, record.plan.to)?;
            if exists(&record.plan.target)? {
                check_stamp(
                    Tree::read(&record.plan.target, Access::Read, &cancel)?.stamp,
                    stamp,
                )?;
                return record.abort();
            }
            return record.update(State::Undone);
        }
        _ => return Ok(()),
    };
    let _destination = lock_parent(&plan.target, plan.to)?;
    let stage = record.stage_path(&plan);
    if exists(&stage)? {
        return Err(io::Error::other(format!(
            "传输中断，请核实临时项目 {}",
            stage.display()
        )));
    }
    if !exists(&plan.target)? {
        let _source = lock_parent(&plan.source, plan.from)?;
        if identity(&win::open(&plan.source, true, false)?)? == plan.source_id {
            return record.abort();
        }
        return Err(io::Error::other("目标未找到，源项目已替换"));
    }
    let expected = ready.ok_or_else(|| io::Error::other("传输中断，无法确认目标身份"))?;
    check_stamp(
        Tree::read(&plan.target, Access::Read, &cancel)?.stamp,
        expected,
    )?;
    if plan.action == Action::Move {
        let _source = lock_parent(&plan.source, plan.from)?;
        if exists(&plan.source)? {
            return Err(io::Error::other("目标已写入，原路径仍有项目，请人工核实"));
        }
    }
    record.complete(&plan, expected, returning)
}
