use super::activity::Scope;
use super::*;
use crate::agent_api::{fail, ok};
use crate::preferences::{CommandToEditor as Reply, MoveItem, Rules};
use crate::transfer::{self, Action as FileAction, Conflict, Origins, Outcome, Request, Status};
use rules::Mode;
use serde_json::{json, Value};
type Responder = std::sync::mpsc::Sender<Value>;
struct AgentPlan {
    id: String,
    created: Instant,
    preview: Preview,
    stamps: Vec<(u64, u64)>,
}
fn stamp(p: &Path) -> io::Result<(u64, u64)> {
    let m = fs::symlink_metadata(p)?;
    Ok((m.file_size(), m.last_write_time()))
}

use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_PublicDesktop};

type Explain<T> = std::result::Result<T, String>;
fn explain(e: io::Error) -> String {
    e.to_string()
}
enum Intent {
    Agent(String, Responder),
    Paste(u32),
    Move,
    Undo,
    Automatic,
    Collection,
    Recover,
    Dissolve(Box<Group>, Option<usize>),
}
enum Job {
    AgentScan(Rules, Responder),
    Scan(Rules, Mode),
    Legacy(Rules, Vec<(PathBuf, String)>),
    Acknowledge(transfer::Returns),
    ShellChange,
    Execute(Box<Batch>, Option<Conflict>),
    Undo,
    Recover,
}
enum Response {
    Conflict(Box<Batch>, PathBuf),
    Rejected(io::Error),
    AgentScan(Box<Rules>, Responder, io::Result<rules::Scan>),
    Scan(Box<Rules>, Mode, io::Result<rules::Scan>),
    Results(Vec<Outcome>, Intent, io::Result<transfer::Returns>),
    Acknowledged(io::Result<()>),
    ShellChange(io::Result<()>),
}
struct Batch {
    requests: Vec<Request>,
    origins: Origins,
    intent: Intent,
}
impl Batch {
    // Drag/paste uses one directory. Recheck all identities as one unit
    // before prompting or touching the first file, then the transfer layer
    // checks again on locked handles for each actual write.
    fn check(&mut self) -> io::Result<Option<PathBuf>> {
        let paths: Vec<_> = self.requests.iter().map(|r| r.source.clone()).collect();
        self.origins.verify(&paths)?;
        self.origins.pin_directory(&self.requests[0].destination)?;
        Ok(conflicting_target(&self.requests))
    }
}
pub(super) struct Preview {
    storage: StorageRoot,
    layout: Layout,
    settings: Settings,
    planned: Vec<(Request, String)>,
    origins: Origins,
}
pub(super) struct Transfers {
    pub(super) shell: shell::Pool,
    running: std::collections::VecDeque<Scope>,
    plan: Option<AgentPlan>,
    results: std::collections::VecDeque<(String, Value)>,
    pub(super) last: String,
    pub(super) desktop: Option<PathBuf>,
    pub(super) preview: Option<Preview>,
    tx: Option<mpsc::Sender<Job>>,
    rx: Receiver<Response>,
    cancel: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    pending: usize,
    undo_blocked: bool,
    automatic_blocked: bool,
}
impl Transfers {
    pub(super) unsafe fn new(dir: &Path, lab: bool, hub: HWND) -> Self {
        let desktop = if lab {
            Some(dir.join("desktop"))
        } else {
            config::known(&FOLDERID_Desktop)
        };
        let journal = dir.join("transfers");
        let (tx, jobs) = mpsc::channel();
        let (out, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let h = hub.0 as isize;
        let root = desktop.clone();
        let thread = thread::spawn(move || {
            let outcome = |watch: &mut rules::Watch, results: Vec<Outcome>, intent: Intent| {
                let snapshot = if matches!(intent, Intent::Recover | Intent::Undo)
                    || results
                        .iter()
                        .any(|r| r.action == FileAction::Move && r.status == Status::Done)
                {
                    root.as_deref()
                        .ok_or_else(|| io::Error::other("桌面暂不可用。"))
                        .and_then(|desktop| transfer::pending_returns(&journal, desktop))
                } else {
                    Ok(transfer::Returns::default())
                };
                if let Ok(returns) = &snapshot {
                    watch.suppress_verified(&returns.items);
                }
                Response::Results(results, intent, snapshot)
            };
            let mut watch = rules::Watch::default();
            while let Ok(job) = jobs.recv() {
                if stop.load(Ordering::Relaxed)
                    && !matches!(job, Job::ShellChange | Job::Acknowledge(_))
                {
                    // Finish durable bookkeeping for operations that already
                    // ran, but never begin a new transfer during shutdown.
                    continue;
                }
                let result = match job {
                    Job::AgentScan(rules, reply) => {
                        let scan = root
                            .as_deref()
                            .ok_or_else(|| io::Error::other("桌面暂不可用。"))
                            .and_then(|dir| {
                                rules::Watch::default().scan(dir, &rules, Mode::Manual)
                            });
                        Response::AgentScan(Box::new(rules), reply, scan)
                    }
                    Job::Scan(rules, mode) => {
                        let scan = root
                            .as_ref()
                            .ok_or_else(|| io::Error::other("桌面暂不可用。"))
                            .and_then(|dir| watch.scan(dir, &rules, mode));
                        Response::Scan(Box::new(rules), mode, scan)
                    }
                    Job::Legacy(rules, links) => {
                        let scan = root
                            .as_ref()
                            .ok_or_else(|| io::Error::other("桌面暂不可用。"))
                            .and_then(|dir| watch.legacy(dir, &rules, &links));
                        Response::Scan(Box::new(rules), Mode::Manual, scan)
                    }
                    Job::Acknowledge(returns) => {
                        Response::Acknowledged(transfer::acknowledge_returns(&journal, returns))
                    }
                    Job::ShellChange => {
                        Response::ShellChange(transfer::mark_shell_change(&journal))
                    }
                    Job::Recover => {
                        outcome(&mut watch, transfer::recover(&journal), Intent::Recover)
                    }
                    Job::Undo => outcome(
                        &mut watch,
                        transfer::undo_last(&journal, Conflict::KeepBoth, &stop),
                        Intent::Undo,
                    ),
                    Job::Execute(mut batch, policy) => {
                        match policy.map_or_else(|| batch.check(), |_| Ok(None)) {
                            Err(e) => Response::Rejected(e),
                            Ok(Some(path)) if !lab => Response::Conflict(batch, path),
                            Ok(_) => {
                                let Batch {
                                    requests,
                                    origins,
                                    intent,
                                } = *batch;
                                let results = if matches!(intent, Intent::Agent(..)) {
                                    transfer::execute_plan(&journal, &requests, &stop, &origins)
                                } else {
                                    transfer::execute_checked(
                                        &journal,
                                        &requests,
                                        policy.unwrap_or(Conflict::Skip),
                                        &stop,
                                        &origins,
                                    )
                                };
                                outcome(&mut watch, results, intent)
                            }
                        }
                    }
                };
                if out.send(result).is_err() {
                    break;
                }
                let _ = PostMessageW(Some(HWND(h as _)), host::JOB, WPARAM(0), LPARAM(0));
            }
        });
        let mut state = Self {
            shell: Default::default(),
            running: Default::default(),
            plan: None,
            results: Default::default(),
            last: "本次启动后还没有文件操作记录。".into(),
            desktop,
            preview: None,
            tx: Some(tx),
            rx,
            cancel,
            thread: Some(thread),
            pending: 0,
            undo_blocked: false,
            automatic_blocked: false,
        };
        if dir.join("transfers").is_dir() {
            state.send(Job::Recover);
        }
        state
    }
    fn send(&mut self, job: Job) {
        let reserved = match &job {
            Job::Execute(batch, ..) => Some(Scope::transfers(&batch.requests)),
            Job::Undo | Job::Recover => Some(Scope::All),
            _ => None,
        };
        if self.tx.as_ref().is_some_and(|tx| tx.send(job).is_ok()) {
            if let Some(scope) = reserved {
                self.running.push_back(scope);
            }
            self.pending += 1;
        }
    }
    pub(super) fn overlaps(&self, scope: &Scope) -> bool {
        self.shell.overlaps(scope) || self.running.iter().any(|s| s.overlaps(scope))
    }
    pub(super) fn busy(&self) -> bool {
        self.pending != 0 || self.shell.busy()
    }
    pub(super) fn finish(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.tx.take();
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}
impl Drop for Transfers {
    fn drop(&mut self) {
        self.finish();
    }
}

fn mark_loose(settings: &mut Settings, items: &[(PathBuf, transfer::Identity)]) -> io::Result<()> {
    let protected: HashMap<String, _> = items
        .iter()
        .map(|(path, id)| {
            let key =
                lexical_path_key(path).ok_or_else(|| io::Error::other("无法识别归还路径。"))?;
            Ok((key, id))
        })
        .collect::<io::Result<_>>()?;
    settings
        .loose
        .retain(|old| !protected.contains_key(old.split('\0').next().unwrap_or(old)));
    settings.loose.extend(
        protected
            .into_iter()
            .map(|(key, id)| format!("{key}\0{}", id.text())),
    );
    Ok(())
}

fn conflicting_target(requests: &[Request]) -> Option<PathBuf> {
    let mut destinations = HashSet::new();
    requests.iter().map(transfer::target_path).find(|target| {
        !matches!(fs::symlink_metadata(target), Err(e) if e.kind() == io::ErrorKind::NotFound)
            || lexical_path_key(target).is_none_or(|k| !destinations.insert(k))
    })
}

fn within(path: &Path, parent: &Path) -> bool {
    let (Some(path), Some(parent)) = (lexical_path_key(path), lexical_path_key(parent)) else {
        return false;
    };
    path == parent
        || path
            .strip_prefix(&parent)
            .is_some_and(|tail| tail.starts_with('\\'))
}
fn separate(path: &Path, other: &Path) -> bool {
    !within(path, other) && !within(other, path)
}
fn ordinary(path: &Path) -> bool {
    path.ancestors()
        .all(|p| fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & 0x400 == 0))
}
fn proposed(root: &Path, title: &str, taken: &HashSet<PathBuf>) -> Explain<PathBuf> {
    let mut name: String = title
        .trim()
        .chars()
        .take(90)
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    name.truncate(name.trim_end_matches([' ', '.']).len());
    if name.is_empty() {
        return Err("请使用有效的盒子名称。".into());
    }
    let first = name.split('.').next().unwrap().to_ascii_uppercase();
    if matches!(
        first.as_str(),
        "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
    ) || first.starts_with("LPT")
        || first.starts_with("COM")
    {
        name.insert(0, '_');
    }
    for i in 1..=10000 {
        let path = root.join(if i == 1 {
            name.clone()
        } else {
            format!("{name} ({i})")
        });
        if !taken
            .iter()
            .any(|p| lexical_path_key(p) == lexical_path_key(&path))
        {
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(path),
                Err(e) => return Err(e.to_string()),
                Ok(_) => {}
            }
        }
    }
    Err("无法在收纳目录中创建新的独立文件夹。".into())
}

/// A missing default folder is valid for a dry run. Pin the parent in that
/// case and refuse to adopt a folder that appeared after the preview.
#[derive(Debug)]
struct StorageRoot {
    path: PathBuf,
    anchor: transfer::Identity,
    missing: bool,
}

impl StorageRoot {
    fn inspect(path: PathBuf, allow_create: bool) -> Explain<Self> {
        let missing = match fs::symlink_metadata(&path) {
            Ok(_) => false,
            Err(e) if allow_create && e.kind() == io::ErrorKind::NotFound => true,
            Err(_) => {
                return Err(format!(
                    "收纳目录暂不可用。请核对设置中的路径。\n{}",
                    path.display()
                ))
            }
        };
        let existing = if missing {
            path.parent().ok_or("收纳目录无效。")?
        } else {
            &path
        };
        let anchor = transfer::Directory::lock(existing, false)
            .map_err(|_| {
                format!(
                    "请选择可用的收纳目录，不能使用文件、符号链接或重解析点。\n{}",
                    path.display()
                )
            })?
            .id();
        Ok(Self {
            path,
            anchor,
            missing,
        })
    }

    fn open(&self) -> Explain<transfer::Directory> {
        let existing = if self.missing {
            self.path.parent().ok_or("收纳目录无效。")?
        } else {
            &self.path
        };
        let guard = transfer::Directory::lock(existing, false).map_err(explain)?;
        if guard.id() != self.anchor {
            return Err("预览后收纳目录已变化，请重新预览。".into());
        }
        if !self.missing {
            return Ok(guard);
        }
        fs::create_dir(&self.path).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => "预览后收纳目录已变化，请重新预览。".into(),
            _ => format!(
                "无法创建默认收纳目录，请在设置中心更改路径。\n{}\n{e}",
                self.path.display()
            ),
        })?;
        transfer::Directory::lock(&self.path, false).map_err(explain)
    }
}

impl Desk {
    pub(super) fn permitted(&self, path: &Path) -> bool {
        if lexical_path_key(path).is_none() {
            return false;
        }
        if !self.lab {
            return true;
        }
        if !within(path, &self.dir) {
            return false;
        }
        let existing = path.ancestors().find(|p| p.exists());
        existing.is_some_and(|p| ordinary(p) && within(p, &self.dir))
    }
    pub(super) fn default_storage(&self) -> Option<PathBuf> {
        config::default_storage(self.lab.then_some(self.dir.as_path()))
    }
    fn storage(&self, settings: &Settings) -> Explain<StorageRoot> {
        let implicit = settings.storage_root.is_empty();
        let root = if implicit {
            self.default_storage()
                .ok_or("无法定位用户目录，请在设置中心指定收纳根目录。")?
        } else {
            PathBuf::from(&settings.storage_root)
        };
        if !self.permitted(&root) {
            return Err("收纳目录不可用。".into());
        }
        if self
            .files
            .desktop
            .as_ref()
            .is_none_or(|p| !separate(&root, p))
        {
            return Err("收纳目录需要与桌面分开。".into());
        }
        if !self.lab
            && (!separate(&root, &self.dir)
                || std::env::current_exe()
                    .ok()
                    .is_some_and(|p| p.parent().is_some_and(|dir| !separate(&root, dir)))
                || unsafe { config::known(&FOLDERID_PublicDesktop) }
                    .is_some_and(|p| !separate(&root, &p)))
        {
            return Err("请选择独立于应用、配置和公共桌面的收纳目录。".into());
        }
        let managed = self
            .layout
            .groups
            .iter()
            .flat_map(|g| &g.tabs)
            .any(|t| matches!(&t.content, Content::Managed(p) if within(p, &root)));
        StorageRoot::inspect(root, implicit && !managed)
    }
    pub(super) fn validate_storage(&self, settings: &Settings) -> Explain<()> {
        self.storage(settings).map(drop)
    }
    pub(super) fn managed_tab(&self, title: &str) -> Explain<Tab> {
        self.storage(&self.settings).and_then(|root| {
            let path = proposed(&root.path, title, &HashSet::new())?;
            let _guard = root.open()?;
            fs::create_dir(&path).map_err(explain)?;
            Ok(Tab::new(title.into(), Content::Managed(path)))
        })
    }
    pub(super) unsafe fn create_managed(&mut self, title: &str) -> Option<Tab> {
        match self.managed_tab(title) {
            Ok(tab) => Some(tab),
            Err(e) => {
                self.report(&e);
                None
            }
        }
    }
    pub(super) fn watch_desktop_baseline(&mut self) {
        if self.settings.rules.realtime && !self.files.automatic_blocked {
            self.files
                .send(Job::Scan(self.settings.rules.clone(), Mode::Baseline));
        }
    }
    pub(super) fn watch_desktop(&mut self, startup: bool) {
        let rules = &self.settings.rules;
        if self.files.automatic_blocked || !(rules.startup || rules.realtime) {
            return;
        }
        let mode = if !startup {
            Mode::Changes
        } else if rules.startup {
            Mode::Startup
        } else {
            Mode::Baseline
        };
        self.files.send(Job::Scan(rules.clone(), mode));
    }
    pub(super) unsafe fn preview_candidates(&mut self, migrate: bool) -> Explain<()> {
        self.files.preview = None;
        self.validate_storage(&self.settings)?;
        let rules = self.settings.rules.clone();
        let job = if migrate {
            let links = self.legacy_links().collect();
            Job::Legacy(rules, links)
        } else {
            Job::Scan(rules, Mode::Manual)
        };
        self.files.send(job);
        Ok(())
    }

    fn legacy_links(&self) -> impl Iterator<Item = (PathBuf, String)> + '_ {
        self.layout
            .groups
            .iter()
            .flat_map(|g| &g.tabs)
            .flat_map(|t| {
                let items: &[PathBuf] = match &t.content {
                    Content::Links(items) => items,
                    _ => &[],
                };
                items.iter().map(move |p| (p.clone(), t.title.clone()))
            })
    }

    fn prepare_collection(&self, scan: rules::Scan, manual: bool) -> Explain<(Preview, usize)> {
        let storage = self.storage(&self.settings)?;
        let root = &storage.path;
        let mut directories = HashMap::<String, PathBuf>::new();
        let mut taken = HashSet::new();
        let mut unmatched = scan.unmatched;
        let mut planned = Vec::new();
        let legacy: HashSet<_> = if manual {
            HashSet::new()
        } else {
            self.legacy_links()
                .filter_map(|(p, _)| lexical_path_key(&p))
                .collect()
        };
        let mut origins = Origins::capture(&[]).map_err(explain)?;
        let desktop = self
            .files
            .desktop
            .as_deref()
            .filter(|dir| self.permitted(dir))
            .ok_or("桌面暂不可用。")?;
        for (source, label) in scan.matches {
            let Some(id) = scan.identities.get(&source) else {
                return Err("未能核对源项目，请重新预览。".into());
            };
            let Some(key) = lexical_path_key(&source) else {
                unmatched += 1;
                continue;
            };
            if source.parent() != Some(desktop)
                || (!manual
                    && (legacy.contains(&key)
                        || self.settings.loose.contains(&key)
                        || self
                            .settings
                            .loose
                            .contains(&format!("{key}\0{}", id.text()))))
            {
                unmatched += 1;
                continue;
            }
            let destination = if let Some(path) = directories.get(&label) {
                path.clone()
            } else {
                let mut existing =
                    self.layout
                        .groups
                        .iter()
                        .flat_map(|g| &g.tabs)
                        .filter_map(|t| match &t.content {
                            Content::Managed(path) if t.title == label => Some(path),
                            _ => None,
                        });
                let dir = if let Some(path) = existing.next() {
                    if existing.next().is_some()
                        || !self.permitted(path)
                        || !ordinary(path)
                        || !path.is_dir()
                        || !within(path, root)
                    {
                        return Err(format!(
                            "「{label}」的收纳位置不唯一或不可用。请先在盒子管理中核对。"
                        ));
                    }
                    origins.pin_directory(path).map_err(explain)?;
                    path.clone()
                } else {
                    proposed(root, &label, &taken)?
                };
                taken.insert(dir.clone());
                directories.insert(label.clone(), dir.clone());
                dir
            };
            if within(&destination, &source) {
                unmatched += 1;
                continue;
            }
            origins
                .include_scanned(&source, scan.parent, *id)
                .map_err(explain)?;
            planned.push((
                Request {
                    source,
                    destination,
                    action: FileAction::Move,
                },
                label,
            ));
        }
        Ok((
            Preview {
                storage,
                layout: self.layout.clone(),
                settings: self.settings.clone(),
                planned,
                origins,
            },
            unmatched,
        ))
    }
    pub(super) fn agent_preview(&mut self, reply: Responder) -> Explain<()> {
        self.validate_storage(&self.settings)?;
        self.files
            .send(Job::AgentScan(self.settings.rules.clone(), reply));
        Ok(())
    }
    fn agent_plan(&mut self, mut scan: rules::Scan) -> Explain<Value> {
        let matched = std::mem::take(&mut scan.matched_rules);
        let skipped = std::mem::take(&mut scan.skipped)
            .into_iter()
            .map(|(path, reason)| json!({"source":path,"reason":reason}))
            .collect::<Vec<_>>();
        let (preview, unmatched) = self.prepare_collection(scan, true)?;
        let id = format!(
            "{:?}",
            unsafe { windows::Win32::System::Com::CoCreateGuid() }.map_err(|e| e.to_string())?
        );
        let mut items = Vec::new();
        let mut stamps = Vec::new();
        for (r, label) in &preview.planned {
            let target = transfer::target_path(r);
            let rule = matched.get(&r.source);
            stamps.push(stamp(&r.source).map_err(explain)?);
            items.push(json!({"source":r.source,"destination":target,"category":label,"rule":rule,
            "conflict":!matches!(fs::symlink_metadata(&target),Err(e) if e.kind()==io::ErrorKind::NotFound)}));
        }
        let data = json!({"plan_id":id,"ttl_seconds":300,"items":items,"unmatched":unmatched,"skipped":skipped});
        self.files.plan = Some(AgentPlan {
            id,
            created: Instant::now(),
            preview,
            stamps,
        });
        Ok(data)
    }
    pub(super) fn collection_result(&self, id: &str) -> Option<Value> {
        self.files
            .results
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, v)| v.clone())
    }
    pub(super) unsafe fn agent_apply(&mut self, id: &str, reply: Responder) -> Explain<Value> {
        let stale = || {
            fail(
                "plan_stale",
                "Plan expired or inputs changed. Preview again.",
            )
        };
        if !self.files.plan.as_ref().is_some_and(|p| p.id == id) {
            return Ok(stale());
        }
        let plan = self.files.plan.take().unwrap();
        let preview = plan.preview;
        if plan.created.elapsed().as_secs() >= 300
            || preview.layout != self.layout
            || preview.settings != self.settings
        {
            return Ok(stale());
        }
        let mut paths = Vec::new();
        let mut targets = HashSet::new();
        for ((r, _), before) in preview.planned.iter().zip(plan.stamps) {
            if stamp(&r.source).ok() != Some(before) {
                return Ok(stale());
            }
            let target = transfer::target_path(r);
            if !matches!(fs::symlink_metadata(&target),Err(e) if e.kind()==io::ErrorKind::NotFound)
                || lexical_path_key(&target).is_none_or(|key| !targets.insert(key))
            {
                return Ok(fail(
                    "conflict",
                    format!("Target exists or is inaccessible: {}", target.display()),
                ));
            }
            paths.push(r.source.clone());
        }
        if preview.origins.verify(&paths).is_err() {
            return Ok(stale());
        }
        if paths.is_empty() {
            let response = ok(json!({"plan_id":id,"items":[],"completed":0}));
            if self.files.results.len() >= 8 {
                self.files.results.pop_front();
            }
            self.files
                .results
                .push_back((id.to_owned(), response.clone()));
            return Ok(response);
        }
        match self.collect_into(preview, Intent::Agent(id.to_owned(), reply)) {
            Ok(()) => Ok(Value::Null),
            Err(e) => Ok(fail("conflict", e)),
        }
    }
    unsafe fn plan(&mut self, scan: rules::Scan, manual: bool) -> Explain<()> {
        let (preview, unmatched) = self.prepare_collection(scan, manual)?;
        let planned = &preview.planned;
        if manual {
            if self.lab {
                println!("PREVIEW candidates={} unmatched={unmatched}", planned.len());
            }
            let list = planned
                .iter()
                .map(|(r, label)| MoveItem {
                    source: r.source.display().to_string(),
                    destination: transfer::target_path(r).display().to_string(),
                    category: label.clone(),
                })
                .collect();
            self.files.preview = Some(preview);
            if let Some(editor) = &self.editor {
                editor.tell(Reply::Collection(list, unmatched));
            }
        } else if !planned.is_empty() {
            self.collect_into(preview, Intent::Automatic)?;
        }
        Ok(())
    }
    pub(super) unsafe fn submit_collection(&mut self, paths: Vec<String>) -> Explain<()> {
        let mut preview = self.files.preview.take().ok_or("请先预览待收纳的文件。")?;
        if preview.layout != self.layout || preview.settings != self.settings {
            return Err("预览后布局或设置发生变化，请重新预览。".into());
        }
        let wanted: HashSet<_> = paths.into_iter().map(PathBuf::from).collect();
        preview.planned.retain(|(r, _)| wanted.contains(&r.source));
        if wanted.is_empty() || wanted.len() != preview.planned.len() {
            return Err("请选择预览列表中的文件。".into());
        }
        self.collect_into(preview, Intent::Collection)?;
        self.report("收纳已开始。");
        Ok(())
    }
    unsafe fn collect_into(&mut self, preview: Preview, intent: Intent) -> Explain<()> {
        let Preview {
            storage,
            planned,
            mut origins,
            ..
        } = preview;
        let root = &storage.path;
        let mut layout = self.layout.clone();
        let mut added = None;
        let mut created = HashSet::new();
        for (r, title) in &planned {
            let dir = &r.destination;
            if created.contains(dir) {
                continue;
            }
            if layout
                .groups
                .iter()
                .flat_map(|g| &g.tabs)
                .any(|t| matches!(&t.content,Content::Managed(p) if p==dir))
            {
                if !ordinary(dir) {
                    return Err(format!("目标目录不可用。{}", dir.display()));
                }
                origins.pin_directory(dir).map_err(explain)?;
                continue;
            }
            if dir.parent() != Some(root.as_path()) || fs::symlink_metadata(dir).is_ok() {
                return Err("收纳目录已变化，请重新预览。".into());
            }
            let tab = Tab::new(title.clone(), Content::Managed(dir.clone()));
            if let Some(t) = layout
                .groups
                .iter_mut()
                .flat_map(|g| &mut g.tabs)
                .find(|t| {
                    t.title == *title && matches!(&t.content,Content::Links(v) if v.is_empty())
                })
            {
                t.content = tab.content;
                t.order.by = Sort::Manual;
            } else if let Some(id) = added {
                if !layout.add_tab(id, tab) {
                    return Err("组合标签已达到上限。".into());
                }
            } else {
                let screen = &self.screens[0];
                let a = screen.area;
                let place = screen.place(R::new(
                    a.x + a.w / 3,
                    a.y + a.h / 5,
                    scale(420, screen.dpi),
                    scale(286, screen.dpi),
                ));
                let id = layout.add_group(place, tab);
                if id == 0 {
                    return Err("无法创建收纳盒子，请检查盒子数量。".into());
                }
                added = Some(id);
            }
            created.insert(dir.clone());
        }
        let requests: Vec<_> = planned.into_iter().map(|(r, _)| r).collect();
        if self.files.overlaps(&Scope::transfers(&requests)) {
            return Err(shell::IN_USE.into());
        }
        let conflict = if matches!(intent, Intent::Collection) {
            self.conflict(conflicting_target(&requests))
        } else {
            Conflict::Skip
        };
        if conflict == Conflict::Cancel {
            return Err("已取消收纳。".into());
        }
        let _guard = storage.open()?;
        let mut made = Vec::new();
        let prepare = (|| {
            origins.pin_directory(root)?;
            for path in created {
                fs::create_dir(&path)?;
                made.push(path.clone());
                origins.pin_directory(&path)?;
            }
            self.writer.commit(&layout, &self.settings)
        })();
        if let Err(err) = prepare {
            for path in made {
                let _ = fs::remove_dir(path);
            }
            return Err(format!("未开始收纳。{err}"));
        }
        self.layout = layout;
        self.sync_catalog(true);
        self.refresh_editor();
        self.request_render();
        self.files.send(Job::Execute(
            Box::new(Batch {
                requests,
                origins,
                intent,
            }),
            Some(conflict),
        ));
        Ok(())
    }
    unsafe fn conflict(&self, target: Option<PathBuf>) -> Conflict {
        if self.isolated {
            return Conflict::Skip;
        }
        let Some(target) = target else {
            return Conflict::Skip;
        };
        match ui::choose(
            self.hub,
            "文件名冲突",
            "如何处理这批文件中的重名项目？",
            &format!("目标目录或所选文件中已有同名项目。\n{}", target.display()),
            &[
                "保留两份\n给新放入的文件或文件夹自动添加序号。",
                "跳过重名项目\n保留原件，继续处理其余项目。",
            ],
        ) {
            Some(0) => Conflict::KeepBoth,
            Some(1) => Conflict::Skip,
            _ => Conflict::Cancel,
        }
    }

    pub(super) unsafe fn confirm_dissolve(&mut self, g: &Group, only: Option<usize>) -> bool {
        if self.isolated {
            return false;
        }
        let tabs: Vec<_> = g
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| only.is_none_or(|n| i == n).then_some(t))
            .collect();
        let has_notes = tabs
            .iter()
            .any(|t| matches!(&t.content,Content::Notes(items) if !items.is_empty()));
        let paths: Vec<_> = tabs
            .iter()
            .filter_map(|t| {
                if let Content::Managed(p) = &t.content {
                    Some(p)
                } else {
                    None
                }
            })
            .collect();
        let subject = if tabs.len() == 1 {
            format!("「{}」", tabs[0].title)
        } else {
            format!("组合盒子及其中 {} 个标签", tabs.len())
        };
        let note = if has_notes {
            "文本事项和提醒会从当前布局移除。"
        } else {
            ""
        };
        if paths.is_empty() {
            return ui::confirm(
                self.hub,
                &format!("解散{subject}？文件会留在原位置。{note}"),
            );
        }
        let mapping = if tabs.iter().any(|t| matches!(t.content, Content::Folder(_))) {
            "映射文件夹中的文件会保留在原处。"
        } else {
            ""
        };
        match ui::choose(
            self.hub,
            "解散盒子",
            &format!("如何处理{subject}中的文件？"),
            &format!("可在下一步核对要移回桌面的文件。{mapping}{note}"),
            &[
                "保留收纳目录并解散\n所有文件留在当前目录。",
                "预览要移回桌面的项目\n确认后移回文件，全部成功后解散盒子。",
            ],
        ) {
            Some(1) => {
                let Some(desktop) = self.files.desktop.clone() else {
                    return false;
                };
                let mut files = Vec::new();
                for path in paths {
                    if !ordinary(path) {
                        self.report("收纳目录不可用，已保留盒子。");
                        return false;
                    }
                    let all = fs::read_dir(path).and_then(|it| {
                        it.map(|e| e.map(|f| f.path()))
                            .collect::<io::Result<Vec<_>>>()
                    });
                    let Ok(all) = all else {
                        self.report("无法完整读取收纳目录，已保留盒子。");
                        return false;
                    };
                    files.extend(all);
                }
                if files.is_empty() {
                    return true;
                }
                files.sort();
                let Ok(mut origins) = Origins::capture(&files) else {
                    self.report("无法核对所有项目，已保留盒子。");
                    return false;
                };
                if let Err(e) = origins.pin_directory(&desktop) {
                    self.report(&format!("无法核对桌面目录。{e}"));
                    return false;
                }
                let total = files.len();
                let pages = total.div_ceil(10);
                for (page, items) in files.chunks(10).enumerate() {
                    let preview = items
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let action = if page + 1 == pages {
                        "移回桌面并解散盒子"
                    } else {
                        "下一页"
                    };
                    let heading =
                        format!("将 {total} 个项目移回桌面？   第 {} / {pages} 页", page + 1);
                    let detail = format!("目标文件夹　{}\n\n{preview}", desktop.display());
                    if ui::choose(self.hub, "移回桌面", &heading, &detail, &[action]).is_none()
                    {
                        return false;
                    }
                }
                self.enqueue(
                    files,
                    desktop,
                    FileAction::Move,
                    Some(origins),
                    Intent::Dissolve(Box::new(g.clone()), only),
                );
                false
            }
            Some(0) => true,
            _ => false,
        }
    }
    pub(super) unsafe fn mark_shell_change(&mut self) {
        self.files.undo_blocked = true;
        self.files.send(Job::ShellChange);
    }
    pub(super) unsafe fn undo_files(&mut self) {
        if self.files.undo_blocked {
            self.report("请在资源管理器中检查最近的文件操作是否可以撤销。");
            return;
        }
        if self.files.busy() {
            self.report("请等待本次文件操作完成。");
            return;
        }
        self.files.send(Job::Undo);
    }
    pub(super) unsafe fn paste(&mut self, id: u64) {
        if self.lab {
            return;
        }
        let Some(n) = self.layout.group(id).map(|g| g.active) else {
            return;
        };
        let seq = windows::Win32::System::DataExchange::GetClipboardSequenceNumber();
        let Some((mut paths, cut)) = crate::clipboard::read() else {
            return;
        };
        let origins = if cut {
            match crate::clipboard::cut_origins(seq, &mut paths) {
                Ok(origins) => Some(origins),
                Err(e) => {
                    self.report(&e.to_string());
                    return;
                }
            }
        } else {
            None
        };
        if paths.is_empty() {
            return;
        }
        let Some(dir) = self.destination(id, n) else {
            return;
        };
        if cut && seq != windows::Win32::System::DataExchange::GetClipboardSequenceNumber() {
            self.report("剪贴板已更换，请重新剪切。");
            return;
        }
        self.enqueue(
            paths,
            dir,
            if cut {
                FileAction::Move
            } else {
                FileAction::Copy
            },
            origins,
            Intent::Paste(if cut { seq } else { 0 }),
        );
    }

    pub(super) unsafe fn destination(&mut self, id: u64, index: usize) -> Option<PathBuf> {
        if let Some(path) = self.directory(id, index) {
            return Some(path);
        }
        let tab = self.layout.group(id)?.tabs.get(index)?;
        if !matches!(&tab.content,Content::Links(items) if items.is_empty()) {
            self.report("请先在设置中心预览并迁移原来的文件引用。");
            return None;
        }
        let title = tab.title.clone();
        let new = self.create_managed(&title)?;
        let dir = new.root()?.to_owned();
        let mut layout = self.layout.clone();
        layout.group_mut(id)?.tabs[index].content = new.content;
        if let Err(e) = self.writer.commit(&layout, &self.settings) {
            self.report(&format!("无法保存新收纳位置。{e}"));
            return None;
        }
        self.layout = layout;
        self.sync_catalog(false);
        self.refresh_editor();
        self.request_render();
        Some(dir)
    }

    fn bind_destination(&self, origins: &mut Origins, dir: &Path) -> io::Result<()> {
        if let Some(id) = self.catalog.lists.get(dir).and_then(|l| l.directory) {
            origins.expect_directory(dir, id)
        } else if origins.has_directory(dir) {
            Ok(())
        } else {
            // Inactive tabs and newly mapped folders can have no listing.
            // Pin these now, never after a delayed right-drag menu.
            origins.pin_directory(dir)
        }
    }
    unsafe fn enqueue(
        &mut self,
        paths: Vec<PathBuf>,
        dir: PathBuf,
        action: FileAction,
        origins: Option<Origins>,
        intent: Intent,
    ) {
        if paths.is_empty() || paths.iter().any(|p| !self.permitted(p)) || !self.permitted(&dir) {
            self.report("源或目标路径不可用。");
            return;
        }
        let mut origins = match origins.map(Ok).unwrap_or_else(|| Origins::capture(&paths)) {
            Ok(ids) => ids,
            Err(e) => {
                self.report(&format!("无法验证源项目。{e}"));
                return;
            }
        };
        if let Err(e) = self.bind_destination(&mut origins, &dir) {
            self.report(&format!("无法验证目标文件夹。{e}"));
            return;
        }
        let requests: Vec<_> = paths
            .into_iter()
            .filter(|p| action != FileAction::Move || p.parent() != Some(&dir))
            .map(|source| Request {
                source,
                destination: dir.clone(),
                action,
            })
            .collect();
        if requests.is_empty() {
            return;
        }
        if self.files.overlaps(&Scope::transfers(&requests)) {
            self.report(shell::IN_USE);
            return;
        }
        self.files.send(Job::Execute(
            Box::new(Batch {
                requests,
                origins,
                intent,
            }),
            None,
        ));
    }
    pub(super) unsafe fn receive(&mut self, item: host::Incoming) -> Result<()> {
        let valid = self.panels.get(&item.target.id).is_some_and(|panel| {
            let targets = panel.targets();
            panel.files().hwnd() == item.window
                && targets.generation == item.generation
                && targets.action(item.target, &item.paths, item.keys) == Some(item.effect)
        });
        if !valid {
            self.report("投放目标刚刚发生变化，请重新拖放。");
            return Ok(());
        }
        self.place(Some(item.target), item.paths, item.keys, item.origins)
    }
    pub(super) fn subfolder(&self, dest: Dest) -> Option<PathBuf> {
        let g = self.layout.group(dest.id)?;
        let slot = self.slot(dest.id, dest.tab);
        if slot.tab != g.active || !matches!(g.current().content, Content::Folder(_)) {
            return None;
        }
        let path = self.path(dest.id, dest.over?)?;
        let dir = self.directory(dest.id, slot.tab)?;
        self.catalog
            .lists
            .get(&dir)?
            .entries
            .iter()
            .any(|r| r.path == path && r.folder)
            .then_some(path)
    }
    pub(super) unsafe fn place(
        &mut self,
        target: Option<Dest>,
        paths: Vec<PathBuf>,
        keys: crate::ole::Keys,
        mut origins: Origins,
    ) -> Result<()> {
        let Some(first) = paths.first() else {
            return Ok(());
        };
        let pos = host::cursor();
        let (dir, default) = if let Some(dest) = target {
            if dest.heading && keys.alt && paths.len() == 1 && first.is_dir() {
                if let Err(e) = origins.verify(&paths) {
                    self.report(&format!("拖放源已发生变化。{e}"));
                    return Ok(());
                }
                return self.map(Some((dest.id, None)), pos, first.clone());
            }
            let index = self.slot(dest.id, dest.tab).tab;
            let Some(tab) = self.layout.group(dest.id).and_then(|g| g.tabs.get(index)) else {
                return Ok(());
            };
            // A legacy empty tab is the only target whose resolution creates
            // a directory and commits a new mapping before the transfer runs.
            if matches!(&tab.content, Content::Links(items) if items.is_empty()) {
                if let Err(e) = origins.verify(&paths) {
                    self.report(&format!("拖放源已发生变化。{e}"));
                    return Ok(());
                }
            }
            let mapped = matches!(tab.content, Content::Folder(_));
            let folder = self.subfolder(dest).filter(|dir| !paths.contains(dir));
            if folder.is_none() && !keys.right && !keys.ctrl && !keys.alt && !keys.shift {
                if let Some(current) = self.directory(dest.id, index) {
                    if paths.iter().all(|p| p.parent() == Some(current.as_path())) {
                        if let Err(e) = origins.verify(&paths) {
                            self.report(&format!("拖放源已发生变化。{e}"));
                            return Ok(());
                        }
                        return self.reorder_files(dest, &paths);
                    }
                }
            }
            let Some(dir) = folder.or_else(|| self.destination(dest.id, index)) else {
                return Ok(());
            };
            let default = if mapped && paths.iter().any(|p| !transfer::same_volume(p, &dir)) {
                FileAction::Copy
            } else {
                FileAction::Move
            };
            (dir, default)
        } else {
            let Some(dir) = self.files.desktop.clone() else {
                return Ok(());
            };
            (dir, FileAction::Move)
        };
        if let Err(e) = self.bind_destination(&mut origins, &dir) {
            self.report(&format!("无法核对投放目标。{e}"));
            return Ok(());
        }
        let action = if keys.right && !self.isolated {
            let dpi = self.screens[nearest(&self.screens, pos)].dpi;
            ui::drop_menu(self.hub, pos, dpi as u32, self.dark(), keys)?
        } else {
            keys.action(default)
        };
        if let Some(action) = action {
            self.enqueue(paths, dir, action, Some(origins), Intent::Move);
        }
        Ok(())
    }
    unsafe fn reorder_files(&mut self, dest: Dest, paths: &[PathBuf]) -> Result<()> {
        let slot = self.slot(dest.id, dest.tab);
        let Some(group) = self.layout.group(dest.id) else {
            return Ok(());
        };
        if group.active != slot.tab
            || slot.category.is_some()
            || group.current().order.by != Sort::Manual
            || group.current().order.dates
        {
            return Ok(());
        }
        let Some(page) = self.pages.get(&dest.id) else {
            return Ok(());
        };
        let mut order = page.paths().to_owned();
        if pages::move_before(&mut order, paths, dest.before) {
            let before = self.layout.clone();
            let tab = &mut self.layout.group_mut(dest.id).unwrap().tabs[slot.tab];
            if let Content::Links(items) = &mut tab.content {
                *items = order;
            } else {
                if let Some(dir) = paths.first().and_then(|p| p.parent()) {
                    tab.order.manual.retain(|p| p.parent() != Some(dir));
                }
                if tab.order.manual.len() + order.len() > MAX_LINKS {
                    tab.order.manual.clear();
                }
                tab.order.manual.extend(order);
            }
            return self.changed(before);
        }
        Ok(())
    }

    pub(super) unsafe fn job_done(&mut self) -> Result<()> {
        while let Ok(message) = self.files.rx.try_recv() {
            self.files.pending = self.files.pending.saturating_sub(1);
            match message {
                Response::Rejected(err) => {
                    self.files.running.pop_front();
                    self.report(&format!("无法核对文件或目标目录，已取消操作。{err}"));
                }
                Response::Conflict(batch, path) => {
                    self.files.running.pop_front();
                    if !self.exit {
                        let choice = self.conflict(Some(path));
                        if choice != Conflict::Cancel {
                            self.files.send(Job::Execute(batch, Some(choice)));
                        }
                    }
                }
                Response::AgentScan(rules, reply, scan) => {
                    let response = if *rules != self.settings.rules {
                        fail("plan_stale", "Rules changed")
                    } else {
                        match scan.map_err(explain).and_then(|scan| self.agent_plan(scan)) {
                            Ok(v) => ok(v),
                            Err(e) => fail("operation_failed", e),
                        }
                    };
                    let _ = reply.send(response);
                }
                Response::Scan(rules, mode, result) => {
                    if self.exit || (self.files.automatic_blocked && mode != Mode::Manual) {
                        continue;
                    }
                    if *rules != self.settings.rules {
                        if mode == Mode::Manual {
                            self.tell(Reply::Error("整理规则已更新，请重新预览。".into()));
                        }
                        continue;
                    }
                    if mode == Mode::Manual && self.editor.is_none() && !self.lab {
                        continue;
                    }
                    match result {
                        Ok(scan) => {
                            if scan.retry && mode != Mode::Manual {
                                self.timer(T_RULES, 2000);
                            }
                            if mode != Mode::Baseline
                                && (mode == Mode::Manual || !scan.matches.is_empty())
                            {
                                if let Err(e) = self.plan(scan, mode == Mode::Manual) {
                                    if mode == Mode::Manual {
                                        self.tell(Reply::Error(e));
                                    } else {
                                        self.report(&e);
                                    }
                                }
                            }
                        }
                        Err(e) if mode == Mode::Manual => {
                            self.tell(Reply::Error(format!("桌面读取失败。{e}")));
                        }
                        Err(e) => self.report(&format!("桌面读取失败。{e}")),
                    }
                }
                Response::ShellChange(result) => {
                    self.files.undo_blocked = result.is_err();
                    if let Err(e) = result {
                        self.report(&format!("无法记录上一次系统文件操作，已暂停文件撤销。{e}"));
                    }
                }
                Response::Acknowledged(Ok(())) => {}
                Response::Acknowledged(Err(e)) => self.pause_automatic(&e.to_string()),
                Response::Results(results, intent, returns) => {
                    self.files.running.pop_front();
                    let unresolved = (matches!(intent, Intent::Recover) && !results.is_empty())
                        || results.iter().any(|r| r.status == Status::Incomplete);
                    let response = if let Intent::Agent(id, reply) = &intent {
                        let completed = results.iter().filter(|r| r.status == Status::Done).count();
                        let mut response = if completed == results.len() {
                            ok(Value::Null)
                        } else {
                            fail(
                                "partial",
                                "Collection stopped. Inspect item results before retrying.",
                            )
                        };
                        response["data"] = json!({"plan_id":id,"completed":completed,"items":results.iter().map(|r|json!({"source":r.source,"destination":r.target,"status":format!("{:?}",r.status),"message":r.message})).collect::<Vec<_>>()});
                        Some((id.clone(), reply.clone(), response))
                    } else {
                        None
                    };
                    let paint = self.completed(results, intent);
                    if unresolved {
                        self.pause_automatic("有未完成的文件操作，请在整理规则中核对最近结果。");
                    }
                    if let Err(e) = returns.and_then(|items| self.record_returns(items)) {
                        self.pause_automatic(&e.to_string());
                    }
                    if let Some((id, reply, response)) = response {
                        if self.files.results.len() >= 8 {
                            self.files.results.pop_front();
                        }
                        self.files.results.push_back((id, response.clone()));
                        let _ = reply.send(response);
                    }
                    paint?;
                }
            }
        }
        Ok(())
    }
    unsafe fn pause_automatic(&mut self, detail: &str) {
        self.files.automatic_blocked = true;
        self.stop(T_RULES);
        self.report(&format!(
            "已暂停自动收纳。{detail} 核对原件与目标后，请重启 PomDesk 复查。"
        ));
    }
    // Releasing a 0.x reference is an explicit choice to leave the file
    // alone. Attribute it to this file, not a later namesake.
    pub(super) unsafe fn keep_desktop(&mut self, id: u64) -> Result<()> {
        if self.files.busy() {
            self.report("正在处理文件，请稍后再试。");
            return Ok(());
        }
        let Some(group) = self.layout.group(id) else {
            return Ok(());
        };
        let Content::Links(paths) = &group.current().content else {
            return Ok(());
        };
        let Some(desktop) = &self.files.desktop else {
            self.report("暂时无法读取桌面，已保留旧版引用。");
            return Ok(());
        };
        let mut settings = self.settings.clone();
        let result = rules::desktop_items(desktop, paths)
            .and_then(|items| mark_loose(&mut settings, &items));
        if let Err(e) = result {
            self.report(&format!("无法核对桌面文件，已保留旧版引用。{e}"));
            return Ok(());
        }
        let mut next = self.layout.clone();
        let group = next.group_mut(id).unwrap();
        group.tabs[group.active].content = Content::Links(Vec::new());
        if let Err(e) = self.writer.commit(&next, &settings) {
            self.report(&format!("无法保存设置，已保留旧版引用。{e}"));
            return Ok(());
        }
        self.settings = settings;
        let old = std::mem::replace(&mut self.layout, next);
        self.changed(old)
    }

    fn record_returns(&mut self, snapshot: transfer::Returns) -> io::Result<()> {
        if snapshot.is_empty() {
            return Ok(());
        }
        // Acknowledge only after the exclusion reaches disk. A crash between
        // these two writes will replay the same file IDs, never the path alone.
        if !snapshot.items.is_empty() {
            mark_loose(&mut self.settings, &snapshot.items)?;
            self.writer.commit(&self.layout, &self.settings)?;
        }
        if !self.exit {
            self.files.send(Job::Acknowledge(snapshot));
        }
        Ok(())
    }
    unsafe fn finish_migration(&mut self, directory: &Path) {
        let Some((id, index, tab)) = self.layout.groups.iter().find_map(|g| {
            g.tabs
                .iter()
                .enumerate()
                .find(|(_, t)| matches!(&t.content,Content::Managed(p) if p==directory))
                .map(|(i, t)| (g.id, i, t.clone()))
        }) else {
            return;
        };
        let Some(legacy) = self
            .layout
            .groups
            .iter_mut()
            .flat_map(|g| &mut g.tabs)
            .find(|t| {
                t.title == tab.title
                    && matches!(&t.content,Content::Links(items) if items.is_empty())
            })
        else {
            return;
        };
        legacy.content = tab.content;
        self.detach_layout(id, Some(index));
        self.prune();
        self.navigation.retain(&self.layout);
        self.undo.clear();
    }

    unsafe fn completed(&mut self, results: Vec<Outcome>, intent: Intent) -> Result<()> {
        if results.is_empty() {
            if matches!(intent, Intent::Undo) {
                self.report("没有可以撤销的文件操作。");
            }
            return Ok(());
        }
        let done = results.iter().filter(|r| r.status == Status::Done).count();
        let ok = done == results.len();
        use std::fmt::Write;
        self.files.last = format!("成功 {done} 项，共 {} 项。", results.len());
        for r in &results {
            let action = match r.action {
                FileAction::Copy => "复制",
                FileAction::Move => "移动",
                FileAction::Link => "创建快捷方式",
            };
            let status = match r.status {
                Status::Done => "完成",
                Status::Unchanged => "无变化",
                Status::Skipped => "跳过",
                Status::Cancelled => "已取消",
                Status::Failed => "失败",
                Status::Incomplete => "未完成",
            };
            let _ = write!(
                self.files.last,
                "\n{action} · {status}　{} → {}　{}",
                r.source.display(),
                r.target.display(),
                r.message
            );
        }
        let mut save = false;
        for r in &results {
            if self.lab {
                println!(
                    "TRANSFER {:?} {:?} {} => {} {}",
                    r.action,
                    r.status,
                    r.source.display(),
                    r.target.display(),
                    r.message
                );
            }
            if r.status != Status::Done || r.action != FileAction::Move {
                continue;
            }
            if let Some(key) = lexical_path_key(&r.source) {
                let count = self.settings.loose.len();
                self.settings
                    .loose
                    .retain(|k| k.split('\0').next() != Some(key.as_str()));
                save |= self.settings.loose.len() != count;
            }
            if self.layout.update_file(&r.source, None) {
                save = true;
                if matches!(intent, Intent::Collection | Intent::Agent(..)) {
                    if let Some(dir) = r.target.parent() {
                        self.finish_migration(dir);
                    }
                }
            }
            for old in &mut self.undo {
                old.layout.update_file(&r.source, None);
            }
        }
        if save {
            self.writer.save(&self.layout, &self.settings);
        }
        if let Intent::Paste(seq) = intent {
            if seq != 0 && !self.lab {
                crate::clipboard::delivered(
                    seq,
                    results
                        .iter()
                        .filter(|r| r.action == FileAction::Move && r.status == Status::Done)
                        .map(|r| r.source.clone()),
                );
                if ok {
                    crate::clipboard::consumed(seq);
                }
                self.clipboard_changed()?;
            }
        }
        if ok {
            if let Intent::Dissolve(ref original, index) = intent {
                let id = original.id;
                let managed = original
                    .tabs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, t)| match &t.content {
                        Content::Managed(p) if index.is_none_or(|n| n == i) => Some(p),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                if self
                    .layout
                    .group(id)
                    .is_some_and(|g| g.tabs == original.tabs)
                    && !managed.is_empty()
                    && managed.iter().all(|p| {
                        ordinary(p) && fs::read_dir(p).is_ok_and(|mut d| d.next().is_none())
                    })
                {
                    let before = self.layout.clone();
                    self.detach_layout(id, index);
                    self.changed(before)?;
                } else {
                    self.report("盒子或文件夹已有新的变化，已移回选定项目并保留盒子。");
                }
            }
        }
        if !matches!(intent, Intent::Agent(..))
            && (!ok || matches!(intent, Intent::Collection | Intent::Undo | Intent::Recover))
        {
            let label = match intent {
                Intent::Recover => "存在未完成的操作",
                Intent::Undo => "撤销",
                Intent::Collection => "收纳",
                _ => "文件操作",
            };
            let mut message = format!("{label}，成功 {done} 项，共 {} 项。", results.len());
            for r in results.iter().filter(|r| r.status != Status::Done).take(5) {
                message.push_str(&format!("\n{}　{}", r.source.display(), r.message));
            }
            self.report(&message);
        }
        self.sync_catalog(true);
        self.refresh_editor();
        self.paint(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preflight_rejects_replaced_destination_or_one_replaced_source() {
        let sample = tempfile::tempdir().unwrap();
        let dir = sample.path();
        let dest = dir.join("usb");
        fs::create_dir(&dest).unwrap();
        let paths = [dir.join("first.txt"), dir.join("second.txt")];
        for path in &paths {
            fs::write(path, b"original").unwrap();
        }
        let mut origins = Origins::capture(&paths).unwrap();
        let displayed = transfer::Directory::lock(&dest, false).unwrap().id();
        origins.expect_directory(&dest, displayed).unwrap();
        let mut batch = Batch {
            requests: paths
                .iter()
                .map(|source| Request {
                    source: source.clone(),
                    destination: dest.clone(),
                    action: FileAction::Move,
                })
                .collect(),
            origins,
            intent: Intent::Move,
        };
        assert_eq!(batch.check().unwrap(), None);
        fs::write(dest.join("first.txt"), b"existing").unwrap();
        assert_eq!(batch.check().unwrap(), Some(dest.join("first.txt")));
        fs::rename(&dest, dir.join("detached")).unwrap();
        fs::create_dir(&dest).unwrap();
        assert!(batch.check().is_err());
        assert!(dest.read_dir().unwrap().next().is_none());
        batch.origins = Origins::capture(&paths).unwrap();
        batch.origins.pin_directory(&dest).unwrap();
        fs::rename(&paths[1], dir.join("saved")).unwrap();
        fs::write(&paths[1], b"replacement").unwrap();
        assert!(batch.check().is_err());
        assert_eq!(fs::read(&paths[0]).unwrap(), b"original");
        assert_eq!(fs::read(&paths[1]).unwrap(), b"replacement");
    }

    #[test]
    fn conflicts_detected_across_tabs_before_the_first_move() {
        let sample = tempfile::tempdir().unwrap();
        let destination = sample.path().join("uncreated");
        let requests = [r"D:\first\Report.PDF", r"D:\second\report.pdf"].map(|s| Request {
            source: s.into(),
            destination: destination.clone(),
            action: FileAction::Move,
        });
        assert_eq!(conflicting_target(&requests[..1]), None);
        assert_eq!(
            conflicting_target(&requests),
            Some(destination.join("report.pdf"))
        );
    }
    #[test]
    fn storage_must_not_overlap_the_desktop_or_application() {
        let desktop = Path::new(r"C:\Users\A\Desktop");
        assert!(!separate(desktop, Path::new(r"c:\users\a\DESKTOP\test")));
        assert!(!separate(desktop, Path::new(r"c:\users\a")));
        assert!(separate(desktop, Path::new(r"C:\Users\A\DesktopData")));
        assert!(!within(Path::new(r"C:\test\..\foo"), Path::new(r"C:\test")));
    }
}
