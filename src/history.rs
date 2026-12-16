use crate::{
    model::{lexical_path_key, Content, Layout},
    preferences::BackupInfo,
    settings::Settings,
    store::{self, invalid, MAX_BYTES},
};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use windows::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetSystemTimeAsFileTime,
        Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime},
    },
};

mod preview;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup<L, S> {
    version: u32,
    layout: L,
    settings: S,
}

pub(crate) fn encode(layout: &Layout, settings: &Settings) -> io::Result<Vec<u8>> {
    layout.validate().map_err(invalid)?;
    settings.validate().map_err(invalid)?;
    let bytes = serde_json::to_vec(&Backup {
        version: 1,
        layout,
        settings,
    })?;
    if bytes.len() > MAX_BYTES * 2 {
        return Err(invalid("备份文件过大。"));
    }
    Ok(bytes)
}

fn read(path: &Path) -> io::Result<(Layout, Settings)> {
    let data: Backup<Layout, serde_json::Value> =
        serde_json::from_slice(&store::bounded_read(path, MAX_BYTES * 2)?)?;
    if data.version != 1 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "不支持此备份版本。",
        ));
    }
    data.layout.validate().map_err(invalid)?;
    let settings = Settings::decode(data.settings)?;
    Ok((data.layout, settings))
}

pub fn default_directory(dir: &Path) -> PathBuf {
    dir.join("history")
}

fn directory(dir: &Path, settings: &Settings) -> PathBuf {
    if settings.backup_path.is_empty() {
        default_directory(dir)
    } else {
        PathBuf::from(&settings.backup_path)
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Kind {
    Manual,
    Imported,
    Checkpoint,
    Daily,
}

impl Kind {
    fn manual(self) -> bool {
        matches!(self, Self::Manual | Self::Imported)
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Manual => "pomdesk-manual-",
            Self::Imported => "pomdesk-import-",
            Self::Checkpoint => "pomdesk-point-",
            Self::Daily => "pomdesk-daily-",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        let stem = name.strip_suffix(".json")?;
        [Self::Manual, Self::Imported, Self::Checkpoint, Self::Daily]
            .into_iter()
            .find(|kind| {
                stem.strip_prefix(kind.prefix())
                    .is_some_and(|n| n.len() == 20 && n.bytes().all(|b| b.is_ascii_digit()))
            })
    }
}

struct Entry {
    path: PathBuf,
    kind: Kind,
    stamp: u64,
}

impl Entry {
    fn id(&self) -> String {
        format!("{}:{}", self.path.display(), self.stamp)
    }
}

fn entries(dir: &Path, settings: &Settings) -> io::Result<Vec<Entry>> {
    let mut items = Vec::new();
    let legacy = dir.join("backup.json");
    if legacy.try_exists()? && legacy.symlink_metadata()?.is_file() {
        items.push(Entry {
            stamp: legacy.metadata()?.last_write_time(),
            path: legacy,
            kind: Kind::Manual,
        });
    }
    let local = dir.join("history");
    let folder = directory(dir, settings);
    collect(&local, &mut items)?;
    if folder != local {
        if let Err(error) = collect(&folder, &mut items) {
            if items.is_empty() {
                return Err(error);
            }
        }
    }
    items.sort_by_key(|item| std::cmp::Reverse(item.stamp));
    Ok(items)
}

fn collect(folder: &Path, items: &mut Vec<Entry>) -> io::Result<()> {
    match fs::read_dir(folder) {
        Ok(files) => {
            for file in files {
                let file = file?;
                let Some(kind) = Kind::parse(&file.file_name().to_string_lossy()) else {
                    continue;
                };
                let meta = file.metadata()?;
                if meta.is_file() {
                    items.push(Entry {
                        path: file.path(),
                        kind,
                        stamp: meta.last_write_time(),
                    });
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    Ok(())
}

fn find(dir: &Path, settings: &Settings, id: &str) -> io::Result<Entry> {
    entries(dir, settings)?
        .into_iter()
        .find(|entry| entry.id() == id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "备份已改变，请刷新后重试。"))
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn now() -> u64 {
    ticks(unsafe { GetSystemTimeAsFileTime() })
}

fn local(stamp: u64) -> io::Result<SYSTEMTIME> {
    let utc = FILETIME {
        dwLowDateTime: stamp as u32,
        dwHighDateTime: (stamp >> 32) as u32,
    };
    let mut system = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&utc, &mut system).map_err(io::Error::other)?;
        SystemTimeToTzSpecificLocalTime(None, &system, &mut local).map_err(io::Error::other)?;
    }
    Ok(local)
}

fn day(stamp: u64) -> io::Result<u64> {
    let mut value = FILETIME::default();
    unsafe { SystemTimeToFileTime(&local(stamp)?, &mut value).map_err(io::Error::other)? }
    Ok(ticks(value) / 864_000_000_000)
}

fn record(folder: &Path, kind: Kind, bytes: &[u8]) -> io::Result<()> {
    publish_record(folder, kind, bytes).map(drop)
}

pub fn agent_backup(
    dir: &Path,
    layout: &Layout,
    settings: &Settings,
    manual: bool,
) -> io::Result<String> {
    let (folder, kind) = if manual {
        (directory(dir, settings), Kind::Manual)
    } else {
        (dir.join("history"), Kind::Checkpoint)
    };
    let path = publish_record(&folder, kind, &encode(layout, settings)?)?;
    let stamp = fs::metadata(&path)?.last_write_time();
    Ok(Entry { path, kind, stamp }.id())
}

fn publish_record(folder: &Path, kind: Kind, bytes: &[u8]) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let mut serial = now();
    loop {
        let path = folder.join(format!("{}{serial:020}.json", kind.prefix()));
        match store::publish(&path, bytes) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => serial += 1,
            result => return result.map(|_| path),
        }
    }
}

pub fn manual(dir: &Path, layout: &Layout, settings: &Settings) -> io::Result<()> {
    record(
        &directory(dir, settings),
        Kind::Manual,
        &encode(layout, settings)?,
    )
}

pub fn checkpoint(dir: &Path, layout: &Layout, settings: &Settings) -> io::Result<()> {
    let bytes = encode(layout, settings)?;
    let folder = directory(dir, settings);
    if let Ok(items) = entries(dir, settings) {
        if let Some(last) = items
            .first()
            .filter(|entry| entry.kind == Kind::Checkpoint && entry.path.parent() == Some(&folder))
        {
            if day(last.stamp)? == day(now())?
                && store::bounded_read(&last.path, MAX_BYTES * 2).is_ok_and(|saved| saved == bytes)
            {
                return Ok(());
            }
        }
    }
    match record(&folder, Kind::Checkpoint, &bytes) {
        Err(_) if !settings.backup_path.is_empty() => {
            record(&dir.join("history"), Kind::Checkpoint, &bytes)
        }
        result => result,
    }
}

pub(crate) fn major_change(old: &Layout, new: &Layout) -> bool {
    let mut moved = 0;
    old.groups.len() != new.groups.len()
        || old.groups.iter().any(|group| {
            let Some(next) = new.group(group.id) else {
                return true;
            };
            if next.rect != group.rect {
                moved += 1;
                if moved > 1 {
                    return true;
                }
            }
            group.tabs.len() != next.tabs.len()
                || group
                    .tabs
                    .iter()
                    .zip(&next.tabs)
                    .any(|(a, b)| match (&a.content, &b.content) {
                        (Content::Links(_), Content::Links(_)) => false,
                        (Content::Managed(a), Content::Managed(b))
                        | (Content::Folder(a), Content::Folder(b)) => a != b,
                        (a, b) => std::mem::discriminant(a) != std::mem::discriminant(b),
                    })
        })
}

pub(crate) fn daily(
    dir: &Path,
    layout: &Layout,
    settings: &Settings,
    last: &mut Option<u64>,
) -> io::Result<()> {
    let today = day(now())?;
    if *last == Some(today) {
        return Ok(());
    }
    let folder = directory(dir, settings);
    let mut saved = false;
    let mut expired = Vec::new();
    for entry in entries(dir, settings)? {
        if entry.kind.manual() {
            continue;
        }
        let created = day(entry.stamp)?;
        if created == today && entry.kind == Kind::Daily && entry.path.parent() == Some(&folder) {
            saved |= read(&entry.path).is_ok();
        } else if today.saturating_sub(created) >= u64::from(settings.backup_days)
            && read(&entry.path).is_ok()
        {
            expired.push(entry.path);
        }
    }
    if !saved {
        record(&folder, Kind::Daily, &encode(layout, settings)?)?;
    }
    for path in expired {
        fs::remove_file(path)?;
    }
    *last = Some(today);
    Ok(())
}

pub fn export(layout: &Layout, settings: &Settings, path: &Path) -> io::Result<()> {
    if !settings.references_exist(layout) {
        return Err(invalid("设置中引用的盒子不在当前布局中。"));
    }
    store::publish(path, &encode(layout, settings)?)
}

fn external(
    path: &Path,
    current: &Settings,
    default_root: Option<&Path>,
) -> io::Result<(Layout, Settings)> {
    let (mut layout, mut settings) = read(path)?;
    if !settings.references_exist(&layout) {
        return Err(invalid("备份中的设置与布局不匹配。"));
    }
    settings.backup_path.clone_from(&current.backup_path);
    settings.storage_root.clone_from(&current.storage_root);
    settings.login_startup = current.login_startup;
    settings.disable_automatic_moves();
    let root = if current.storage_root.is_empty() {
        default_root.and_then(lexical_path_key)
    } else {
        lexical_path_key(Path::new(&current.storage_root))
    };
    for tab in layout.groups.iter_mut().flat_map(|group| &mut group.tabs) {
        if let Content::Managed(path) = &tab.content {
            let inside = root.as_ref().is_some_and(|root| {
                lexical_path_key(path).is_some_and(|key| key.starts_with(&format!(r"{root}\")))
            });
            if !inside {
                tab.content = Content::Folder(path.clone());
            }
        }
    }
    layout.validate().map_err(invalid)?;
    Ok((layout, settings))
}

pub fn import(
    dir: &Path,
    settings: &Settings,
    path: &Path,
    default_root: Option<&Path>,
) -> io::Result<()> {
    let (layout, imported) = external(path, settings, default_root)?;
    record(
        &directory(dir, settings),
        Kind::Imported,
        &encode(&layout, &imported)?,
    )
}

pub fn list(dir: &Path, current: &Layout, settings: &Settings) -> io::Result<Vec<BackupInfo>> {
    let mut items = Vec::new();
    for entry in entries(dir, settings)? {
        let Ok((layout, _)) = read(&entry.path) else {
            continue;
        };
        let time = local(entry.stamp)?;
        let date = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
        );
        items.push(preview::describe(
            current,
            &layout,
            entry.id(),
            date,
            entry.kind.manual(),
        ));
    }
    Ok(items)
}

pub fn remove(dir: &Path, settings: &Settings, id: &str) -> io::Result<()> {
    let entry = find(dir, settings, id)?;
    read(&entry.path)?;
    fs::remove_file(entry.path)
}

pub fn restore(
    dir: &Path,
    layout: &Layout,
    settings: &Settings,
    id: &str,
    default_root: Option<&Path>,
) -> io::Result<(Layout, Settings)> {
    let entry = find(dir, settings, id)?;
    let target = if entry.kind == Kind::Imported {
        external(&entry.path, settings, default_root)?
    } else {
        read(&entry.path)?
    };
    // The target may select a different backup folder. Both profiles list this one.
    record(
        &dir.join("history"),
        Kind::Checkpoint,
        &encode(layout, settings)?,
    )?;
    Ok(target)
}

pub fn recover(dir: &Path, path: &Path) -> io::Result<()> {
    let (layout, settings) = external(
        path,
        &store::read_settings(dir).unwrap_or_default(),
        crate::config::default_storage(None).as_deref(),
    )?;
    store::repair(dir, &layout, &settings)
}

pub(crate) fn latest(
    dir: &Path,
    settings: Option<&Settings>,
    interrupted: bool,
) -> io::Result<Option<(Layout, Settings)>> {
    let rollback = dir.join("layout.bak");
    let previous = read(&rollback).or_else(|_| {
        let settings = settings.ok_or_else(|| invalid("缺少配套的旧版设置。"))?;
        let (_, layout) = store::read_snapshot(&rollback)?;
        Ok::<_, io::Error>((layout, settings.clone()))
    });
    if interrupted && previous.is_ok() {
        return previous.map(Some);
    }
    let defaults = Settings::default();
    let lookup = settings
        .filter(|s| !s.backup_path.is_empty())
        .or_else(|| previous.as_ref().ok().map(|(_, s)| s))
        .unwrap_or(&defaults);
    let backups = match entries(dir, lookup) {
        Ok(list) => list,
        Err(_) if previous.is_ok() => return previous.map(Some),
        Err(error) => return Err(error),
    };
    let stamp = rollback
        .metadata()
        .map(|m| m.last_write_time())
        .unwrap_or(0);
    let mut damaged = false;
    for entry in backups {
        if entry.kind == Kind::Imported {
            continue;
        }
        if previous.is_ok() && entry.stamp <= stamp {
            break;
        }
        if let Ok(pair) = read(&entry.path) {
            return Ok(Some(pair));
        }
        damaged = true;
    }
    if damaged && previous.is_err() {
        return Err(invalid("找不到有效的备份，请选择其他配置文件恢复。"));
    }
    Ok(previous.ok())
}
