use crate::{
    model::lexical_path_key,
    preferences::Rules,
    transfer::{identity, Identity},
};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, Metadata},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Baseline,
    Startup,
    Changes,
    Manual,
}

pub struct Scan {
    pub parent: Identity,
    pub matches: Vec<(PathBuf, String)>,
    pub identities: HashMap<PathBuf, Identity>,
    pub unmatched: usize,
    pub skipped: Vec<(PathBuf, &'static str)>,
    pub matched_rules: HashMap<PathBuf, String>,
    pub retry: bool,
}

#[derive(Clone, Copy)]
enum State {
    Seen,
    Suppressed,
    Download,
    Waiting {
        size: u64,
        written: u64,
        since: Instant,
    },
}

type Observations = HashMap<Identity, Vec<(PathBuf, State)>>;

#[derive(Default, Clone)]
pub struct Watch {
    previous: Observations,
}

struct Candidate<'a> {
    path: &'a Path,
    name: &'a str,
    metadata: &'a Metadata,
    id: Identity,
    legacy_title: Option<&'a str>,
}

fn attributes(path: &Path) -> io::Result<(Identity, Metadata)> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(path)?;
    Ok((identity(&file)?, file.metadata()?))
}

/// Only the personal desktop is ever scanned automatically. Old releases
/// could also reference other directories, shortcuts and the public desktop.
pub fn desktop_items(
    desktop: &Path,
    references: &[PathBuf],
) -> io::Result<Vec<(PathBuf, Identity)>> {
    let Some(root) = lexical_path_key(desktop) else {
        return Err(io::Error::other("无法识别桌面目录。"));
    };
    let _guard = crate::transfer::Directory::lock(desktop, false)?;
    let mut items = Vec::new();
    for path in references {
        if path.parent().and_then(lexical_path_key).as_ref() != Some(&root) {
            continue;
        }
        match attributes(path) {
            Ok((id, _)) => items.push((path.clone(), id)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(items)
}

fn busy(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| {
        code == ERROR_SHARING_VIOLATION.0 as i32 || code == ERROR_LOCK_VIOLATION.0 as i32
    })
}

fn temporary(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, suffix)| {
        matches!(
            suffix,
            "crdownload"
                | "part"
                | "partial"
                | "download"
                | "opdownload"
                | "aria2"
                | "td"
                | "tmp"
                | "temp"
        )
    })
}

fn transfer_stage(name: &str) -> bool {
    name.starts_with(".pomdesk-") && name.ends_with(".partial")
}

enum Readiness {
    Ready,
    Retry,
    Skip,
}

// Only automatic moves need a conservative preflight. Keep each ancestor
// open while descending so a junction cannot replace it under read_dir.
fn directory_readiness(
    path: &Path,
    root: Identity,
    hidden: bool,
    depth: usize,
    budget: &mut usize,
) -> io::Result<Readiness> {
    if depth > 32 || *budget == 0 {
        return Ok(Readiness::Skip);
    }
    *budget -= 1;
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(path)?;
    let metadata = file.metadata()?;
    let attrs = metadata.file_attributes();
    if attrs & (FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE).0
        != 0
        || (!hidden && attrs & FILE_ATTRIBUTE_HIDDEN.0 != 0)
        || (depth == 0 && (identity(&file)? != root || !metadata.is_dir()))
    {
        return Ok(Readiness::Skip);
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if transfer_stage(&name) {
        return Ok(Readiness::Skip);
    }
    if temporary(&name)
        || name.starts_with("~$")
        || metadata
            .modified()?
            .elapsed()
            .is_ok_and(|age| age < Duration::from_secs(2))
    {
        return Ok(Readiness::Retry);
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            let child = entry?.path();
            match directory_readiness(&child, root, hidden, depth + 1, budget)? {
                Readiness::Ready => {}
                other => return Ok(other),
            }
        }
        if file.metadata()?.last_write_time() != metadata.last_write_time() {
            return Ok(Readiness::Retry);
        }
    }
    Ok(Readiness::Ready)
}

impl Watch {
    pub fn suppress_verified(&mut self, items: &[(PathBuf, Identity)]) {
        for (path, id) in items {
            self.previous
                .insert(*id, vec![(path.clone(), State::Suppressed)]);
        }
    }

    pub fn scan(&mut self, desktop: &Path, rules: &Rules, mode: Mode) -> io::Result<Scan> {
        let (result, next) = self.gather(desktop, rules, mode, None)?;
        if mode != Mode::Manual {
            self.previous = next;
        }
        Ok(result)
    }

    pub fn legacy(
        &self,
        desktop: &Path,
        rules: &Rules,
        links: &[(PathBuf, String)],
    ) -> io::Result<Scan> {
        let titles = links
            .iter()
            .filter_map(|(path, title)| Some((lexical_path_key(path)?, title.as_str())))
            .collect();
        let (mut result, _) = self.gather(desktop, rules, Mode::Manual, Some(&titles))?;
        result.unmatched = links.len().saturating_sub(result.matches.len());
        Ok(result)
    }

    fn gather(
        &self,
        desktop: &Path,
        rules: &Rules,
        mode: Mode,
        legacy: Option<&HashMap<String, &str>>,
    ) -> io::Result<(Scan, Observations)> {
        let parent = crate::transfer::Directory::lock(desktop, false)?;
        let mut result = Scan {
            parent: parent.id(),
            matches: Vec::new(),
            identities: HashMap::new(),
            unmatched: 0,
            skipped: Vec::new(),
            matched_rules: HashMap::new(),
            retry: false,
        };
        let mut next = Observations::new();
        let mut paths = Vec::new();
        let mut downloads = HashSet::new();
        for entry in fs::read_dir(desktop)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if let Some(partial) = name
                .strip_suffix(".aria2")
                .or_else(|| name.strip_suffix(".part"))
            {
                downloads.insert(partial.to_owned());
            }
            if name != "desktop.ini"
                && name != "thumbs.db"
                && !name.starts_with("~$")
                && !transfer_stage(&name)
            {
                paths.push((entry.path(), name));
            }
        }
        paths.sort_unstable_by(|a, b| a.1.cmp(&b.1));
        for (path, name) in paths {
            let Some(key) = lexical_path_key(&path) else {
                continue;
            };
            let legacy_title = match legacy {
                None => None,
                Some(titles) => match titles.get(&key) {
                    Some(&title) => Some(title),
                    None => continue,
                },
            };
            let (id, metadata) = match attributes(&path) {
                Ok(data) => data,
                Err(error) => {
                    if mode == Mode::Manual {
                        result.skipped.push((path.clone(), "unavailable"));
                    }
                    if busy(&error) && matches!(mode, Mode::Startup | Mode::Changes) {
                        result.retry = true;
                    }
                    for (id, names) in &self.previous {
                        if let Some(record) = names.iter().find(|(name, _)| name == &path) {
                            next.entry(*id).or_default().push(record.clone());
                            break;
                        }
                    }
                    continue;
                }
            };
            let attrs = metadata.file_attributes();
            if attrs
                & (FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE).0
                != 0
                || (!rules.hidden && attrs & FILE_ATTRIBUTE_HIDDEN.0 != 0)
            {
                if mode == Mode::Manual {
                    result.skipped.push((path, "filtered"));
                }
                continue;
            }
            // NTFS hard links share an identity. Match an existing name before
            // treating an unfamiliar path to the same file as a rename.
            let old = self.previous.get(&id).and_then(|names| {
                names
                    .iter()
                    .find(|(before, _)| before == &path)
                    .or_else(|| names.first())
            });
            let state = if mode != Mode::Manual && matches!(old, Some((_, State::Suppressed))) {
                State::Suppressed
            } else {
                let eligible = match mode {
                    Mode::Manual => true,
                    Mode::Baseline => false,
                    Mode::Startup => rules.startup,
                    Mode::Changes => match old {
                        Some((_, State::Download | State::Waiting { .. })) => {
                            rules.startup || rules.realtime
                        }
                        Some((before, _)) => rules.realtime && rules.rename && before != &path,
                        None => rules.realtime,
                    },
                };
                if !metadata.is_dir() && (temporary(&name) || downloads.contains(&name)) {
                    if mode == Mode::Manual {
                        result.skipped.push((path.clone(), "download_or_temporary"));
                    }
                    if eligible
                        && mode != Mode::Manual
                        && rules.entries.iter().any(|r| r.enabled && r.automatic)
                    {
                        result.retry = true;
                    }
                    if eligible || rules.realtime {
                        State::Download
                    } else {
                        State::Seen
                    }
                } else if eligible {
                    let item = Candidate {
                        path: &path,
                        name: &name,
                        metadata: &metadata,
                        id,
                        legacy_title,
                    };
                    result.consider(item, rules, mode, old.map(|(_, state)| *state))
                } else {
                    State::Seen
                }
            };
            if mode != Mode::Manual {
                next.entry(id).or_default().push((path, state));
            }
        }
        Ok((result, next))
    }
}

impl Scan {
    fn consider(
        &mut self,
        item: Candidate<'_>,
        rules: &Rules,
        mode: Mode,
        previous: Option<State>,
    ) -> State {
        let Candidate {
            path,
            name,
            metadata,
            id,
            legacy_title,
        } = item;
        let title = if let Some(title) = legacy_title {
            title
        } else {
            let folder = metadata.is_dir()
                || (rules.folder_shortcuts
                    && name.ends_with(".lnk")
                    && crate::recent::resolve(path).is_some_and(|p| p.is_dir()));
            let Some(rule) = rules.matching(name, folder) else {
                self.unmatched += 1;
                if mode == Mode::Manual {
                    self.skipped
                        .push((path.to_path_buf(), "excluded_or_unmatched"));
                }
                return State::Seen;
            };
            if mode == Mode::Manual {
                self.matched_rules
                    .insert(path.to_path_buf(), rule.name.clone());
            }
            if mode != Mode::Manual && !rule.automatic {
                return State::Seen;
            }
            rule.target.trim()
        };
        if metadata.is_dir() && mode != Mode::Manual {
            let mut budget = 4096;
            match directory_readiness(path, id, rules.hidden, 0, &mut budget) {
                Ok(Readiness::Ready) => {}
                Ok(Readiness::Skip) => return State::Seen,
                Err(e) if !busy(&e) && e.kind() != io::ErrorKind::NotFound => return State::Seen,
                _ => {
                    self.retry = true;
                    return State::Download;
                }
            }
        }
        if metadata.is_file() {
            let writing = File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(path)
                .and_then(|f| identity(&f));
            match writing {
                Ok(current) if current != id => return State::Seen,
                Err(ref error) if !busy(error) => return State::Seen,
                _ => (),
            }
            let size = metadata.len();
            let written = metadata.last_write_time();
            let since = match previous {
                Some(State::Waiting {
                    size: last,
                    written: time,
                    since,
                }) if size == last && time == written => Some(since),
                _ => None,
            };
            let stable = match since {
                Some(at) => at.elapsed() >= Duration::from_secs(1),
                None if matches!(previous, Some(State::Waiting { .. })) => false,
                None => metadata.modified().is_ok_and(|time| {
                    time.elapsed()
                        .is_ok_and(|age| age >= Duration::from_secs(2))
                }),
            };
            if writing.is_err() || (mode != Mode::Manual && !stable) {
                if mode != Mode::Manual {
                    self.retry = true;
                }
                return State::Waiting {
                    size,
                    written,
                    since: since.unwrap_or_else(Instant::now),
                };
            }
        }
        self.identities.insert(path.to_owned(), id);
        self.matches.push((path.to_owned(), title.to_owned()));
        State::Seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::Rule;
    use std::time::UNIX_EPOCH;

    struct Sample(tempfile::TempDir);
    impl Sample {
        fn new() -> Self {
            let exe = std::env::current_exe().unwrap();
            Self(tempfile::tempdir_in(exe.parent().unwrap()).unwrap())
        }

        fn path(&self) -> &Path {
            self.0.path()
        }

        fn add(&self, name: &str) -> PathBuf {
            let path = self.path().join(name);
            fs::write(&path, name.as_bytes()).unwrap();
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(UNIX_EPOCH)
                .unwrap();
            path
        }
    }

    fn automatic() -> Rules {
        let mut rules = Rules {
            startup: true,
            realtime: true,
            ..Default::default()
        };
        for rule in &mut rules.entries {
            rule.automatic = true;
        }
        rules
    }

    fn settled(path: &Path) {
        use windows::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES;
        File::options()
            .access_mode(FILE_WRITE_ATTRIBUTES.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH)
            .unwrap();
    }

    #[test]
    fn never_offer_partial_transfer_directories_and_delay_nested_downloads_and_writers() {
        let root = Sample::new();
        let stage = root.path().join(".pomdesk-0001-0003.partial");
        fs::create_dir(&stage).unwrap();
        settled(&stage);
        let dir = root.path().join("project");
        let nested = dir.join("data");
        fs::create_dir_all(&nested).unwrap();
        let partial = root.add("project/data/report.part");
        settled(&nested);
        settled(&dir);
        let rules = automatic();
        let mut watch = Watch::default();
        let first = watch.scan(root.path(), &rules, Mode::Startup).unwrap();
        assert!(first.matches.is_empty() && first.retry);
        assert_eq!(
            watch
                .scan(root.path(), &rules, Mode::Manual)
                .unwrap()
                .matches,
            [(dir.clone(), "目录".into())]
        );
        let completed = nested.join("report.pdf");
        fs::rename(partial, &completed).unwrap();
        settled(&nested);
        let writer = File::options().append(true).open(&completed).unwrap();
        let second = watch.scan(root.path(), &rules, Mode::Changes).unwrap();
        assert!(second.matches.is_empty() && second.retry);
        drop(writer);
        let scan = watch.scan(root.path(), &rules, Mode::Changes).unwrap();
        assert_eq!(scan.matches, [(dir, "目录".into())]);
        assert!(!scan.retry);
    }

    #[test]
    fn hidden_descendants_and_deep_trees_stay_manual() {
        use windows::{core::HSTRING, Win32::Storage::FileSystem::SetFileAttributesW};
        let root = Sample::new();
        let project = root.path().join("project");
        fs::create_dir(&project).unwrap();
        let hidden = root.add("project/private.txt");
        unsafe {
            SetFileAttributesW(&HSTRING::from(hidden.as_path()), FILE_ATTRIBUTE_HIDDEN).unwrap();
        }
        settled(&project);
        let mut deep = root.path().join("deep");
        for _ in 0..33 {
            deep.push("d");
        }
        fs::create_dir_all(&deep).unwrap();
        for folder in deep.ancestors().take(34) {
            settled(folder);
        }
        let mut watch = Watch::default();
        let rules = automatic();
        let scan = watch.scan(root.path(), &rules, Mode::Startup).unwrap();
        assert!(!scan.retry && scan.matches.is_empty());
        assert_eq!(
            watch
                .scan(root.path(), &rules, Mode::Manual)
                .unwrap()
                .matches
                .len(),
            2
        );
    }

    #[test]
    fn baseline_and_rename_do_not_reclaim_manual_items_or_hide_replacements() {
        let root = Sample::new();
        let mut watch = Watch::default();
        let mut rules = automatic();
        let original = root.add("已存在.txt");
        assert!(watch
            .scan(root.path(), &rules, Mode::Baseline)
            .unwrap()
            .matches
            .is_empty());
        let renamed = root.path().join("改名.jpg");
        fs::rename(&original, &renamed).unwrap();
        assert!(watch
            .scan(root.path(), &rules, Mode::Changes)
            .unwrap()
            .matches
            .is_empty());
        rules.rename = true;
        fs::rename(&renamed, &original).unwrap();
        assert_eq!(
            watch
                .scan(root.path(), &rules, Mode::Changes)
                .unwrap()
                .matches,
            [(original.clone(), "文档".into())]
        );
        let returned = root.add("移回.zip");
        watch.suppress_verified(&[(returned.clone(), attributes(&returned).unwrap().0)]);
        assert!(watch
            .scan(root.path(), &rules, Mode::Changes)
            .unwrap()
            .matches
            .is_empty());
        assert_eq!(
            watch
                .scan(root.path(), &rules, Mode::Manual)
                .unwrap()
                .matches
                .len(),
            2
        );
        fs::rename(&returned, &renamed).unwrap();
        let replacement = root.add("移回.zip");
        assert_eq!(
            watch
                .scan(root.path(), &rules, Mode::Changes)
                .unwrap()
                .matches,
            [(replacement, "压缩".into())]
        );
        assert_eq!(fs::read(original).unwrap(), "已存在.txt".as_bytes());
        assert_eq!(fs::read(renamed).unwrap(), "移回.zip".as_bytes());
    }

    #[test]
    fn first_matching_rule_controls_automatic_and_manual_collection() {
        let root = Sample::new();
        let report = root.add("合同甲.PDF");
        root.add("草稿.pdf");
        let mut rules = automatic();
        rules.exclude = "草稿.*".into();
        rules.entries.insert(
            0,
            Rule {
                enabled: true,
                target: "项目".into(),
                patterns: "合同?.*".into(),
                extensions: "pdf;docx".into(),
                ..Default::default()
            },
        );
        let mut watch = Watch::default();
        assert!(watch
            .scan(root.path(), &rules, Mode::Startup)
            .unwrap()
            .matches
            .is_empty());
        let manual = watch.scan(root.path(), &rules, Mode::Manual).unwrap();
        assert_eq!(manual.matches, [(report.clone(), "项目".into())]);
        assert_eq!(manual.unmatched, 1);
        rules.entries[0].enabled = false;
        assert_eq!(
            watch
                .scan(root.path(), &rules, Mode::Startup)
                .unwrap()
                .matches,
            [(report, "文档".into())]
        );
        let added = root.add("新增.JPG");
        assert_eq!(
            watch
                .scan(root.path(), &rules, Mode::Manual)
                .unwrap()
                .matches
                .len(),
            2
        );
        assert_eq!(
            watch
                .scan(root.path(), &rules, Mode::Changes)
                .unwrap()
                .matches,
            [(added, "图片".into())]
        );
    }

    #[test]
    fn startup_retries_writers_and_downloads_without_enabling_realtime() {
        use std::io::Write;
        let root = Sample::new();
        let path = root.add("writing.txt");
        let mut writer = File::options().append(true).open(&path).unwrap();
        let download = root.add("reading.pdf.crdownload");
        let mut rules = automatic();
        rules.realtime = false;
        let mut watch = Watch::default();
        let scan = watch.scan(root.path(), &rules, Mode::Startup).unwrap();
        assert!(scan.retry && scan.matches.is_empty());
        assert!(watch
            .scan(root.path(), &rules, Mode::Manual)
            .unwrap()
            .matches
            .is_empty());
        let final_name = root.path().join("reading.pdf");
        fs::rename(download, &final_name).unwrap();
        root.add("新增文件.txt");
        let scan = watch.scan(root.path(), &rules, Mode::Changes).unwrap();
        assert_eq!(scan.matches, [(final_name, "文档".into())]);
        assert!(scan.retry);
        writer.write_all(b"more").unwrap();
        drop(writer);
        let scan = watch.scan(root.path(), &rules, Mode::Changes).unwrap();
        assert!(scan.retry && scan.matches.is_empty());
        std::thread::sleep(Duration::from_millis(1050));
        let scan = watch.scan(root.path(), &rules, Mode::Changes).unwrap();
        assert_eq!(scan.matches, [(path, "文档".into())]);
        assert!(!scan.retry);
        assert!(watch
            .scan(root.path(), &rules, Mode::Changes)
            .unwrap()
            .matches
            .is_empty());
    }

    #[test]
    fn legacy_preview_keeps_original_groups_and_only_ready_desktop_items() {
        use crate::transfer::Origins;
        use windows::{core::HSTRING, Win32::Storage::FileSystem::SetFileAttributesW};
        let root = Sample::new();
        let source = root.add("工作.txt");
        let hidden = root.add("隐藏.txt");
        let system = root.add("系统.txt");
        let busy = root.add("写入中.txt");
        let _writer = File::options().write(true).open(&busy).unwrap();
        unsafe {
            SetFileAttributesW(&HSTRING::from(hidden.as_path()), FILE_ATTRIBUTE_HIDDEN).unwrap();
            SetFileAttributesW(&HSTRING::from(system.as_path()), FILE_ATTRIBUTE_SYSTEM).unwrap();
        }
        root.add("未引用.txt");
        let links = vec![
            (source.clone(), "原分组".into()),
            (root.add("未完成.part"), "临时".into()),
            (root.path().join("未找到"), "缺失".into()),
            (
                root.path().parent().unwrap().join("外部.txt"),
                "其他".into(),
            ),
            (busy, "写入".into()),
            (system, "系统".into()),
            (hidden.clone(), "私有".into()),
        ];
        let mut rules = Rules {
            entries: vec![],
            ..Default::default()
        };
        let watch = Watch::default();
        let scan = watch.legacy(root.path(), &rules, &links).unwrap();
        assert_eq!(scan.matches, [(source.clone(), "原分组".into())]);
        assert_eq!(scan.unmatched, 6);
        assert_eq!(scan.identities.len(), 1);
        let id = scan.identities[&source];
        let mut origins = Origins::capture(&[]).unwrap();
        origins.include_scanned(&source, scan.parent, id).unwrap();
        let capture = || Origins::capture(std::slice::from_ref(&source)).unwrap();
        assert_eq!(origins, capture());
        fs::rename(&source, root.path().join("原件.txt")).unwrap();
        root.add("工作.txt");
        assert_ne!(origins, capture());
        rules.hidden = true;
        let scan = watch.legacy(root.path(), &rules, &links).unwrap();
        assert_ne!(scan.identities[&source].text(), id.text());
        assert!(scan.matches.contains(&(hidden, "私有".into())));
        assert_eq!(scan.unmatched, 5);
    }

    #[test]
    fn hidden_option_never_includes_system_items_or_nested_files() {
        use windows::{core::HSTRING, Win32::Storage::FileSystem::SetFileAttributesW};
        let root = Sample::new();
        let hidden = root.add("隐藏.txt");
        let system = root.add("系统.txt");
        let folder = root.path().join("目录");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("子文件.txt"), b"nested").unwrap();
        unsafe {
            SetFileAttributesW(&HSTRING::from(hidden.as_path()), FILE_ATTRIBUTE_HIDDEN).unwrap();
            SetFileAttributesW(&HSTRING::from(system.as_path()), FILE_ATTRIBUTE_SYSTEM).unwrap();
        }
        let mut rules = Rules::default();
        let mut watch = Watch::default();
        assert_eq!(
            watch
                .scan(root.path(), &rules, Mode::Manual)
                .unwrap()
                .matches,
            [(folder, "目录".into())]
        );
        rules.hidden = true;
        let scan = watch.scan(root.path(), &rules, Mode::Manual).unwrap();
        assert_eq!(scan.matches.len(), 2);
        assert!(scan.matches.contains(&(hidden, "文档".into())));
    }
}
