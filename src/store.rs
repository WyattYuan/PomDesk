use crate::{history, model::Layout, settings::Settings};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

const VERSION: u32 = 1;
const APP: &str = env!("CARGO_PKG_VERSION");
pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;
const PENDING: &str = "config.pending";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot<T> {
    version: u32,
    #[serde(default)]
    app: String,
    #[serde(default)]
    settings_required: bool,
    layout: T,
}

pub struct Store {
    dir: PathBuf,
    last: Option<Layout>,
    settings: Settings,
    notice: Option<&'static str>,
    daily: Option<u64>,
    backup_error: Option<String>,
}

impl Store {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn notice(&self) -> Option<&str> {
        self.notice
    }

    pub fn take_backup_error(&mut self) -> Option<String> {
        self.backup_error.take()
    }

    pub fn open(dir: PathBuf) -> io::Result<(Store, Option<Layout>)> {
        fs::create_dir_all(&dir)?;
        let primary = dir.join("layout.json");
        let snapshot = optional(read_layout(&primary));
        let preferences = optional(read_settings(&dir));
        let mut oversized = false;
        for error in [snapshot.as_ref().err(), preferences.as_ref().err()]
            .into_iter()
            .flatten()
        {
            match error.kind() {
                ErrorKind::InvalidData | ErrorKind::UnexpectedEof => {}
                ErrorKind::FileTooLarge => oversized = true,
                kind => return Err(io::Error::new(kind, error.to_string())),
            }
        }
        let interrupted = dir.join(PENDING).try_exists()?;
        let mut notice = None;
        let (last, settings) = match (snapshot, preferences) {
            (Ok(Some(snapshot)), Ok(settings))
                if !interrupted && (!snapshot.settings_required || settings.is_some()) =>
            {
                let settings = settings.unwrap_or_default();
                if snapshot.app != APP {
                    history::checkpoint(&dir, &snapshot.layout, &settings)?;
                    write_layout(&dir, &snapshot.layout, &settings)?;
                }
                (Some(snapshot.layout), settings)
            }
            (layout, preferences) => {
                let fresh = !interrupted && matches!(layout, Ok(None)) && preferences.is_ok();
                let settings = preferences
                    .as_ref()
                    .ok()
                    .cloned()
                    .map(Option::unwrap_or_default);
                match history::latest(&dir, settings.as_ref(), interrupted)? {
                    Some((layout, settings)) => {
                        repair(&dir, &layout, &settings)?;
                        notice =
                            Some("上次保存未完成或配置已损坏，已保留原件并恢复最近的有效配置。");
                        (Some(layout), settings)
                    }
                    None if oversized => {
                        return Err(io::Error::new(
                            ErrorKind::FileTooLarge,
                            "配置文件过大，未找到可用的备份。",
                        ));
                    }
                    None if fresh && !dir.join("layout.bak").try_exists()? => {
                        (None, preferences?.unwrap_or_default())
                    }
                    None => return Err(invalid("没有可用的配置。请选择有效备份手动恢复。")),
                }
            }
        };
        let store = Store {
            dir,
            last: last.clone(),
            settings,
            notice,
            daily: None,
            backup_error: None,
        };
        Ok((store, last))
    }

    pub fn save_pair(&mut self, layout: &Layout, settings: &Settings) -> io::Result<()> {
        let layout_changed = self.last.as_ref() != Some(layout);
        let settings_changed = &self.settings != settings;
        if !layout_changed && !settings_changed {
            return Ok(());
        }
        let next = layout_bytes(layout, settings)?;
        let prefs = settings_changed
            .then(|| settings_bytes(settings))
            .transpose()?;
        let (previous, old) = self
            .last
            .as_ref()
            .map_or((layout, settings), |l| (l, &self.settings));
        if self.last.is_some() && history::major_change(previous, layout) {
            history::checkpoint(&self.dir, previous, old)?;
        }
        let rollback = history::encode(previous, old)?;
        let backup = self.dir.join("layout.bak");
        if self.last.is_some() {
            replace(&backup, &rollback)?;
        }
        commit(&self.dir, &next, prefs.as_deref())?;
        if self.last.is_none() {
            if let Err(error) = replace(&backup, &rollback) {
                self.backup_error = Some(format!("配置已保存，无法写入回滚副本。{error}"));
            }
        }
        if self.settings.backup_path != settings.backup_path
            || self.settings.backup_days != settings.backup_days
        {
            self.daily = None;
        }
        self.last = Some(layout.clone());
        self.settings.clone_from(settings);
        if let Err(error) = history::daily(&self.dir, layout, settings, &mut self.daily) {
            self.backup_error = Some(format!("配置已保存，自动备份失败。请检查备份路径。{error}"));
        }
        Ok(())
    }

    #[cfg(test)]
    fn save(&mut self, layout: &Layout) -> io::Result<()> {
        self.save_pair(layout, &self.settings.clone())
    }
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(data) => Ok(Some(data)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn invalid(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.to_owned())
}

pub(crate) fn bounded_read(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(ErrorKind::FileTooLarge, "配置文件过大。"));
    }
    Ok(bytes)
}

fn checked(bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::new(ErrorKind::InvalidInput, "配置文件过大。"));
    }
    Ok(bytes)
}

fn layout_bytes(layout: &Layout, settings: &Settings) -> io::Result<Vec<u8>> {
    layout.validate().map_err(invalid)?;
    checked(serde_json::to_vec(&Snapshot {
        version: VERSION,
        app: APP.to_owned(),
        settings_required: settings != &Settings::default(),
        layout,
    })?)
}

fn settings_bytes(settings: &Settings) -> io::Result<Vec<u8>> {
    settings.validate().map_err(invalid)?;
    checked(serde_json::to_vec_pretty(settings)?)
}

fn write_layout(dir: &Path, layout: &Layout, settings: &Settings) -> io::Result<()> {
    replace(&dir.join("layout.json"), &layout_bytes(layout, settings)?)
}

fn commit(dir: &Path, layout: &[u8], settings: Option<&[u8]>) -> io::Result<()> {
    let primary = dir.join("layout.json");
    let Some(settings) = settings else {
        return replace(&primary, layout);
    };
    let preferences = dir.join("settings.json");
    let previous = optional(File::open(&preferences))?;
    let pending = dir.join(PENDING);
    // A crash before removing the marker rolls the complete pair back on open.
    replace(&pending, b"1")?;
    if let Err(error) = replace(&preferences, settings) {
        fs::remove_file(pending)?;
        return Err(error);
    }
    let result = replace(&primary, layout);
    if result.is_err() {
        match previous {
            Some(previous) => {
                write_atomic(&preferences, previous, |tmp| fs::rename(tmp, &preferences))?
            }
            None => fs::remove_file(&preferences)?,
        }
    }
    fs::remove_file(pending)?;
    result
}

fn parse_layout(bytes: &[u8]) -> io::Result<Snapshot<Layout>> {
    #[derive(Deserialize)]
    struct Header {
        version: u32,
        #[serde(default)]
        app: String,
    }
    let header: Header = serde_json::from_slice(bytes)?;
    if header.version != VERSION
        || (!header.app.is_empty()
            && !crate::updates::version(&header.app).is_ok_and(|version| {
                version <= crate::updates::version(APP).expect("package version")
            }))
    {
        return Err(io::Error::new(ErrorKind::Unsupported, "不支持此布局版本。"));
    }
    let snapshot: Snapshot<Layout> = serde_json::from_slice(bytes)?;
    snapshot.layout.validate().map_err(invalid)?;
    Ok(snapshot)
}

fn read_layout(path: &Path) -> io::Result<Snapshot<Layout>> {
    parse_layout(&bounded_read(path, MAX_BYTES)?)
}

pub(crate) fn read_snapshot(path: &Path) -> io::Result<(Vec<u8>, Layout)> {
    let bytes = bounded_read(path, MAX_BYTES)?;
    let layout = parse_layout(&bytes)?.layout;
    Ok((bytes, layout))
}

pub(crate) fn read_settings(dir: &Path) -> io::Result<Settings> {
    let bytes = bounded_read(&dir.join("settings.json"), MAX_BYTES)?;
    Settings::decode(serde_json::from_slice(&bytes)?)
}

pub(crate) fn repair(dir: &Path, layout: &Layout, settings: &Settings) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

    let next = layout_bytes(layout, settings)?;
    let prefs = settings_bytes(settings)?;
    let mut originals = Vec::new();
    for name in ["layout.json", "settings.json"] {
        let path = dir.join(name);
        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)
            .open(&path);
        if let Some(original) = optional(file)? {
            originals.push((path, original));
        }
    }
    // Keep both handles open until replacement. A writer must not change either
    // original while its unbounded recovery copy is being saved.
    for (path, original) in &mut originals {
        let size = original.metadata()?.len();
        let (name, mut copy) = create_unique(path, "corrupt")?;
        let saved = io::copy(original, &mut copy).and_then(|copied| {
            if copied != size {
                return Err(invalid("无法完整保留故障文件，已取消恢复。"));
            }
            copy.sync_all()
        });
        if let Err(error) = saved {
            drop(copy);
            let _ = fs::remove_file(name);
            return Err(error);
        }
    }
    commit(dir, &next, Some(&prefs))
}

fn create_unique(path: &Path, suffix: &str) -> io::Result<(PathBuf, File)> {
    let mut attempt = 0;
    loop {
        let name = path.with_added_extension(format!("{suffix}.{}.{attempt}", std::process::id()));
        match File::create_new(&name) {
            Ok(file) => return Ok((name, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => attempt += 1,
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic(path, bytes, |tmp| fs::rename(tmp, path))
}

pub(crate) fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use windows::{core::HSTRING, Win32::Storage::FileSystem::MoveFileW};
    write_atomic(path, bytes, |tmp| unsafe {
        MoveFileW(&HSTRING::from(tmp), &HSTRING::from(path))
            .map_err(|error| io::Error::from_raw_os_error(error.code().0 & 0xffff))
    })
}

fn write_atomic(
    path: &Path,
    mut input: impl Read,
    commit: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let (tmp, mut file) = create_unique(path, "tmp")?;
    let result = io::copy(&mut input, &mut file).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| commit(&tmp));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Content, Placement, Tab};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .to_owned();
            let dir = root.join(format!(
                "test-layout-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }

        fn open(&self) -> io::Result<(Store, Option<Layout>)> {
            Store::open(self.0.clone())
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn example() -> Layout {
        let mut layout = Layout::default();
        let id = layout.add_group(
            Placement {
                display: r"\\.\DISPLAY2".into(),
                x: -10,
                y: 140,
                w: 320,
                h: 240,
            },
            Tab::new(
                "工作".into(),
                Content::Links(vec![r"D:\未连接\🐈.lnk".into(), r"C:\文件夹".into()]),
            ),
        );
        assert!(layout.add_tab(
            id,
            Tab::new("只读".into(), Content::Folder(r"Z:\未连接".into()))
        ));
        layout.group_mut(id).unwrap().folded = true;
        layout
    }

    #[test]
    fn restart_restores_order_selection_and_explicit_empty_layout() {
        let dir = Sandbox::new();
        let (mut store, initial) = dir.open().unwrap();
        assert_eq!(initial, None);
        store.save(&example()).unwrap();
        let (mut store, actual) = dir.open().unwrap();
        assert_eq!(actual, Some(example()));
        store.save(&Layout::default()).unwrap();
        assert_eq!(dir.open().unwrap().1, Some(Layout::default()));
    }

    #[test]
    fn import_is_preview_only_and_restore_retains_the_current_pair() {
        let dir = Sandbox::new();
        let (mut store, _) = dir.open().unwrap();
        let mut live = example();
        live.add_group(
            live.groups[0].rect.clone(),
            Tab::new("待删除".into(), Content::Recent),
        );
        let settings = Settings {
            storage_root: dir.0.join("本地").display().to_string(),
            ..Default::default()
        };
        store.save_pair(&live, &settings).unwrap();

        let mut target = example();
        target.groups[0].rect.x = 75;
        let mut screen = target.groups[0].rect.clone();
        screen.display = "iMac".into();
        let other = dir.0.join("本地副本");
        target.add_group(
            screen,
            Tab::new("待新增".into(), Content::Managed(other.clone())),
        );
        target.groups[1].id = 3;
        let mut incoming = Settings {
            backup_path: dir.0.join("外部位置").display().to_string(),
            storage_root: other.display().to_string(),
            login_startup: true,
            hotkey: true,
            hotkey_text: "Ctrl+Alt+P".into(),
            ..Default::default()
        };
        incoming.defaults.icon_size = 64;
        incoming.rules.realtime = true;
        incoming.rules.startup = true;
        incoming.rules.entries[0].automatic = true;
        let json = dir.0.join("导出.json");
        history::export(&target, &incoming, &json).unwrap();
        assert_eq!(
            history::export(&live, &settings, &json).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        history::import(&dir.0, &settings, &json, None).unwrap();
        assert_eq!(dir.open().unwrap().1, Some(live.clone()));
        assert!(!other.exists() && !dir.0.join("外部位置").exists());
        let items = history::list(&dir.0, &live, &settings).unwrap();
        let info = items.iter().find(|entry| entry.manual).unwrap();
        assert_eq!(info.added, ["待新增"]);
        assert_eq!(info.removed, ["待删除"]);
        assert_eq!(info.moved, ["只读"]);
        assert!(info.displays.contains("iMac") && info.displays.contains("DISPLAY2"));
        assert_eq!(info.boxes.len(), 2);
        assert_ne!(info.boxes[0][0], info.boxes[1][0]);
        let (layout, restored) =
            history::restore(&dir.0, &live, &settings, &info.id, None).unwrap();
        assert_eq!(layout.groups[1].current().content, Content::Folder(other));
        assert_eq!(restored.storage_root, settings.storage_root);
        assert_eq!(restored.backup_path, settings.backup_path);
        assert!(!restored.rules.realtime && !restored.rules.startup && !restored.login_startup);
        assert!(!restored.rules.entries[0].automatic);
        assert_eq!(restored.defaults.icon_size, 64);
        assert!(restored.hotkey);
        store.save_pair(&layout, &restored).unwrap();
        let (reopened, saved) = dir.open().unwrap();
        assert_eq!(saved, Some(layout.clone()));
        assert_eq!(reopened.settings(), &restored);
        let items = history::list(&dir.0, &layout, &restored).unwrap();
        let before = items
            .iter()
            .find(|entry| !entry.manual && entry.added == ["待删除"])
            .unwrap();
        assert_eq!(
            history::restore(&dir.0, &layout, &restored, &before.id, None).unwrap(),
            (live, settings)
        );
        history::remove(&dir.0, &restored, &info.id).unwrap();
        assert!(history::remove(&dir.0, &restored, "../导出.json").is_err());
        assert!(json.is_file());
    }

    #[test]
    fn changing_backup_folders_leaves_a_reachable_pre_restore_snapshot() {
        let dir = Sandbox::new();
        let old = Settings {
            backup_path: dir.0.join("以前的目录").display().to_string(),
            ..Default::default()
        };
        let current = Settings {
            backup_path: dir.0.join("当前目录").display().to_string(),
            ..Default::default()
        };
        let mut live = example();
        let other = Layout::default();
        let (mut store, _) = dir.open().unwrap();
        store.save_pair(&live, &current).unwrap();
        // A checkpoint made while the old destination was unavailable lives locally.
        fs::write(&old.backup_path, b"occupied").unwrap();
        history::checkpoint(&dir.0, &other, &old).unwrap();
        fs::remove_file(&old.backup_path).unwrap();
        let target = history::list(&dir.0, &live, &current)
            .unwrap()
            .into_iter()
            .find(|b| b.removed == ["只读"])
            .unwrap();
        live.groups[0].rect.x = 123;
        store.save_pair(&live, &current).unwrap();
        let (layout, settings) =
            history::restore(&dir.0, &live, &current, &target.id, None).unwrap();
        assert_eq!(settings, old);
        store.save_pair(&layout, &settings).unwrap();
        let rollback = history::list(&dir.0, &layout, &settings)
            .unwrap()
            .into_iter()
            .find(|b| b.added == ["只读"])
            .unwrap();
        assert_eq!(
            history::restore(&dir.0, &layout, &settings, &rollback.id, None).unwrap(),
            (live, current)
        );
    }

    #[test]
    fn legacy_layout_alone_survives_checkpoint_and_reopen() {
        let dir = Sandbox::new();
        let bytes = match std::env::var_os("POMDESK_LEGACY_LAYOUT") {
            Some(source) => fs::read(source).unwrap(),
            None => serde_json::to_vec(&serde_json::json!({
                "version":1, "layout":example()
            }))
            .unwrap(),
        };
        let old = parse_layout(&bytes).unwrap();
        assert_ne!(old.app, APP);
        let layout = old.layout;
        let original = dir.0.join("layout.json");
        fs::write(&original, bytes).unwrap();
        let (store, saved) = dir.open().unwrap();
        assert!(saved.as_ref() == Some(&layout));
        assert!(!store.settings().rules.startup && !store.settings().rules.realtime);
        let history = history::list(&dir.0, &layout, store.settings()).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(read_layout(&original).unwrap().app, APP);
        let (_, saved) = dir.open().unwrap();
        assert!(saved.as_ref() == Some(&layout));
        assert_eq!(
            history::list(&dir.0, &layout, store.settings())
                .unwrap()
                .len(),
            1
        );
        let tabs = layout.groups.iter().flat_map(|g| &g.tabs);
        let refs: usize = tabs
            .clone()
            .map(|t| match &t.content {
                Content::Links(v) => v.len(),
                _ => 0,
            })
            .sum();
        println!(
            "UPGRADE groups={} tabs={} legacy={} checkpoints={} automatic=false",
            layout.groups.len(),
            tabs.count(),
            refs,
            history.len()
        );
    }

    #[test]
    fn profile_103_upgrades_without_resetting_preferences_or_rewriting_the_source() {
        for enabled in [false, true] {
            let dir = Sandbox::new();
            let layout = example();
            let mut settings = Settings::default();
            settings.defaults.icon_size = 51;
            settings.rules.startup = true;
            let mut previous = serde_json::to_value(&settings).unwrap();
            previous["single_click"] = enabled.into();
            let file = dir.0.join("settings.json");
            let raw = previous.to_string();
            fs::write(&file, &raw).unwrap();
            fs::write(
                dir.0.join("layout.json"),
                serde_json::json!({"version": 1, "app":"1.0.3", "settings_required":true, "layout":layout}).to_string(),
            ).unwrap();
            for _ in 0..2 {
                let (store, saved) = dir.open().unwrap();
                assert!(store.notice().is_none());
                assert_eq!(saved.as_ref(), Some(&layout));
                assert_eq!(store.settings(), &settings);
                assert_eq!(fs::read_to_string(&file).unwrap(), raw);
            }
            let mut future = previous;
            future["unknown_setting"] = true.into();
            assert_eq!(
                Settings::decode(future).unwrap_err().kind(),
                ErrorKind::Unsupported
            );
        }
    }

    #[test]
    fn legacy_profile_and_backup_retain_rules_but_never_move_files_on_upgrade() {
        let dir = Sandbox::new();
        let layout = example();
        let old = serde_json::json!({
            "takeover": true, "defaults":{"icon_size":64},
            "rules": {"startup":true,"realtime":true,"entries":[
                {"enabled":true,"target":"项目","patterns":"*.rs"}
            ]}
        });
        fs::write(dir.0.join("settings.json"), old.to_string()).unwrap();
        fs::write(
            dir.0.join("layout.json"),
            serde_json::json!({"version":1,"layout":layout}).to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("backup.json"),
            serde_json::json!({"version":1,"layout":layout,"settings":old}).to_string(),
        )
        .unwrap();
        for _ in 0..2 {
            let (store, saved) = dir.open().unwrap();
            assert_eq!(saved, Some(layout.clone()));
            let settings = store.settings();
            assert!(!settings.rules.startup && !settings.rules.realtime);
            assert_eq!(settings.rules.entries[0].patterns, "*.rs");
            assert_eq!(settings.defaults.icon_size, 64);
            let history = history::list(&dir.0, &layout, settings).unwrap();
            assert_eq!(history.len(), 2);
            assert_eq!(history.iter().filter(|e| e.manual).count(), 1);
        }
    }

    #[test]
    fn automatic_retention_keeps_manual_foreign_and_damaged_files() {
        use std::time::{Duration, SystemTime};
        let dir = Sandbox::new();
        let folder = dir.0.join("自选目录");
        let mut settings = Settings {
            backup_path: folder.display().to_string(),
            ..Default::default()
        };
        let layout = example();
        let (mut store, _) = dir.open().unwrap();
        store.save_pair(&layout, &settings).unwrap();
        history::manual(&dir.0, &layout, &settings).unwrap();
        history::manual(&dir.0, &layout, &settings).unwrap();
        history::checkpoint(&dir.0, &layout, &settings).unwrap();
        let corrupt = folder.join("pomdesk-daily-00000000000000000012.json");
        fs::write(&corrupt, b"{").unwrap();
        let unrelated = folder.join("other.json");
        fs::write(&unrelated, b"unrelated").unwrap();
        for file in fs::read_dir(&folder).unwrap() {
            let file = File::options()
                .write(true)
                .open(file.unwrap().path())
                .unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(9 * 86400))
                .unwrap();
        }
        let (mut store, _) = dir.open().unwrap();
        store.save_pair(&layout, &settings).unwrap();
        settings.snap = false;
        store.save_pair(&layout, &settings).unwrap();
        settings.animations = false;
        store.save_pair(&layout, &settings).unwrap();
        let items = history::list(&dir.0, &layout, &settings).unwrap();
        assert_eq!(items.iter().filter(|e| e.manual).count(), 2);
        assert_eq!(items.iter().filter(|e| !e.manual).count(), 1);
        assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
        assert_eq!(fs::read(corrupt).unwrap(), b"{");
    }

    #[test]
    fn blocked_backup_path_does_not_block_the_profile_or_a_recovery_point() {
        let dir = Sandbox::new();
        let blocked = dir.0.join("occupied");
        fs::write(&blocked, b"original").unwrap();
        let settings = Settings {
            backup_path: blocked.display().to_string(),
            ..Default::default()
        };
        let (mut store, _) = dir.open().unwrap();
        store.save_pair(&example(), &settings).unwrap();
        assert!(store.take_backup_error().is_some());
        store.save_pair(&Layout::default(), &settings).unwrap();
        let (reopened, saved) = dir.open().unwrap();
        assert_eq!(saved, Some(Layout::default()));
        assert_eq!(reopened.settings(), &settings);
        assert_eq!(
            history::list(&dir.0, &Layout::default(), &settings).unwrap()[0].added,
            ["只读"]
        );
        assert_eq!(fs::read(blocked).unwrap(), b"original");
    }

    #[test]
    fn interrupted_pair_rolls_back_together_and_malformed_settings_are_preserved() {
        let dir = Sandbox::new();
        let (mut store, _) = dir.open().unwrap();
        let settings = Settings {
            snap: false,
            ..Default::default()
        };
        store.save_pair(&example(), &settings).unwrap();
        store
            .save_pair(&Layout::default(), &Settings::default())
            .unwrap();
        fs::write(dir.0.join(PENDING), b"1").unwrap();
        for _ in 0..2 {
            let (restored, layout) = dir.open().unwrap();
            assert_eq!(layout, Some(example()));
            assert_eq!(restored.settings(), &settings);
            assert!(restored.notice().is_some());
            fs::write(dir.0.join("settings.json"), b"{").unwrap();
        }
        assert!(fs::read_dir(&dir.0).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("settings.json.corrupt.")
                && fs::read(path).unwrap() == b"{"
        }));
    }

    #[test]
    fn oversized_profile_recovers_both_files_and_keeps_every_byte() {
        let dir = Sandbox::new();
        let settings = Settings {
            snap: false,
            ..Default::default()
        };
        let (mut store, _) = dir.open().unwrap();
        store.save_pair(&example(), &settings).unwrap();
        let mut bytes = vec![0x7a; MAX_BYTES + 137];
        bytes[MAX_BYTES..].fill(0xe1);
        for name in ["settings.json", "layout.json"] {
            fs::write(dir.0.join(name), &bytes).unwrap();
        }
        let (recovered, layout) = dir.open().unwrap();
        assert_eq!(layout, Some(example()));
        assert_eq!(recovered.settings(), &settings);
        assert!(recovered.notice().is_some());
        for name in ["settings.json", "layout.json"] {
            assert!(fs::read_dir(&dir.0).unwrap().any(|file| {
                let file = file.unwrap();
                file.file_name()
                    .to_string_lossy()
                    .starts_with(&format!("{name}.corrupt."))
                    && fs::read(file.path()).unwrap() == bytes
            }));
        }
        assert!(dir.open().unwrap().0.notice().is_none());
    }

    #[test]
    fn recovery_never_replaces_a_pair_with_an_active_writer() {
        let dir = Sandbox::new();
        let (mut store, _) = dir.open().unwrap();
        store.save(&example()).unwrap();
        let settings = dir.0.join("settings.json");
        let primary = dir.0.join("layout.json");
        fs::write(&settings, b"broken").unwrap();
        fs::write(&primary, b"incomplete").unwrap();
        let writer = File::options().write(true).open(&settings).unwrap();
        assert!(dir.open().is_err());
        assert_eq!(fs::read(&settings).unwrap(), b"broken");
        assert_eq!(fs::read(&primary).unwrap(), b"incomplete");
        drop(writer);
        assert_eq!(dir.open().unwrap().1, Some(example()));
    }

    #[test]
    fn hand_selected_recovery_rejects_broken_pairs_before_replacing_anything() {
        let dir = Sandbox::new();
        let primary = dir.0.join("layout.json");
        fs::write(&primary, b"damaged").unwrap();
        let candidate = dir.0.join("恢复.json");
        fs::write(
            &candidate,
            br#"{"version":1,"layout":{"groups":[]},"settings":{"backup_days":0}}"#,
        )
        .unwrap();
        assert!(history::recover(&dir.0, &candidate).is_err());
        assert_eq!(fs::read(&primary).unwrap(), b"damaged");
        fs::write(
            &candidate,
            br#"{"version":1,"layout":{"groups":[]},"settings":{"boxes":{"9":{"opacity":15}}}}"#,
        )
        .unwrap();
        assert!(history::import(&dir.0, &Settings::default(), &candidate, None).is_err());
        assert_eq!(fs::read(&primary).unwrap(), b"damaged");
        let settings = dir.0.join("settings.json");
        File::create_new(&settings)
            .unwrap()
            .set_len(MAX_BYTES as u64 + 1)
            .unwrap();
        assert_eq!(dir.open().err().unwrap().kind(), ErrorKind::FileTooLarge);
        assert_eq!(fs::metadata(&settings).unwrap().len(), MAX_BYTES as u64 + 1);
        assert_eq!(fs::read(&primary).unwrap(), b"damaged");
        history::export(&example(), &Settings::default(), &dir.0.join("valid.json")).unwrap();
        history::recover(&dir.0, &dir.0.join("valid.json")).unwrap();
        assert_eq!(dir.open().unwrap().1, Some(example()));
    }

    #[test]
    fn repeated_save_then_corruption_recovers_previous_commit() {
        let dir = Sandbox::new();
        let (mut store, _) = dir.open().unwrap();
        store.save(&example()).unwrap();
        store.save(&Layout::default()).unwrap();
        store.save(&Layout::default()).unwrap();
        let primary = dir.0.join("layout.json");
        fs::write(&primary, b"{").unwrap();
        assert_eq!(dir.open().unwrap().1, Some(example()));
        assert!(fs::read_dir(&dir.0)
            .unwrap()
            .any(|f| fs::read(f.unwrap().path()).is_ok_and(|data| data == b"{")));
        fs::remove_file(&primary).unwrap();
        assert_eq!(dir.open().unwrap().1, Some(example()));
        fs::remove_file(dir.0.join("layout.bak")).unwrap();
        assert_eq!(dir.open().unwrap().1, Some(example()));
    }

    #[test]
    fn unknown_version_and_unrecoverable_garbage_do_not_get_reset() {
        let dir = Sandbox::new();
        let (mut store, _) = dir.open().unwrap();
        store.save(&example()).unwrap();
        let primary = dir.0.join("layout.json");
        let future = br#"{"version":2,"other":true}"#;
        fs::write(&primary, future).unwrap();
        assert_eq!(dir.open().err().unwrap().kind(), ErrorKind::Unsupported);
        assert_eq!(fs::read(&primary).unwrap(), future);
        fs::write(&primary, b"broken").unwrap();
        fs::write(dir.0.join("layout.bak"), b"damaged").unwrap();
        for file in fs::read_dir(dir.0.join("history")).unwrap() {
            fs::write(file.unwrap().path(), b"broken").unwrap();
        }
        assert_eq!(dir.open().err().unwrap().kind(), ErrorKind::InvalidData);
        assert_eq!(fs::read(&primary).unwrap(), b"broken");
    }

    #[test]
    fn structural_corruption_fails_both_read_and_write() {
        let dir = Sandbox::new();
        let (mut store, _) = dir.open().unwrap();
        let mut invalid = example();
        invalid.groups[0].active = 2;
        assert!(store.save(&invalid).is_err());
        let primary = dir.0.join("layout.json");
        assert!(!primary.exists());
        fs::write(
            &primary,
            serde_json::to_vec(&Snapshot {
                version: 1,
                app: APP.into(),
                settings_required: false,
                layout: invalid,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(dir.open().err().unwrap().kind(), ErrorKind::InvalidData);
        let mut duplicate = example();
        duplicate.groups.push(duplicate.groups[0].clone());
        assert!(store.save(&duplicate).is_err());
        duplicate.groups[1].id = 2;
        assert!(store.save(&duplicate).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn denied_second_replacement_keeps_the_original_settings_bytes() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = Sandbox::new();
        let (mut store, _) = dir.open().unwrap();
        let original = Settings {
            snap: false,
            ..Default::default()
        };
        store.save_pair(&example(), &original).unwrap();
        let settings = dir.0.join("settings.json");
        let bytes = fs::read(&settings).unwrap();
        let lock = File::options()
            .read(true)
            .share_mode(0)
            .open(dir.0.join("layout.json"))
            .unwrap();
        assert!(store
            .save_pair(&Layout::default(), &Settings::default())
            .is_err());
        assert_eq!(fs::read(&settings).unwrap(), bytes);
        drop(lock);
        let (store, layout) = dir.open().unwrap();
        assert_eq!(layout, Some(example()));
        assert_eq!(store.settings(), &original);
        assert!(store.notice().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn writer_reports_a_rejected_commit_once_and_still_flushes_background_errors() {
        use crate::config::Writer;
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Foundation::HWND;
        let dir = Sandbox::new();
        let (mut store, _) = dir.open().unwrap();
        let layout = example();
        let initial = Settings {
            backup_days: 30,
            ..Settings::default()
        };
        store.save_pair(&layout, &initial).unwrap();
        // Allow reads but refuse replacement, just like the hosted failure trial.
        let _lock = File::options()
            .read(true)
            .share_mode(1)
            .open(dir.0.join("settings.json"))
            .unwrap();
        let mut writer = Writer::new(store, HWND::default());
        assert!(writer.commit(&layout, &Settings::default()).is_err());
        writer
            .finish()
            .expect("caller already received the rejection");

        let (store, _) = dir.open().unwrap();
        let mut writer = Writer::new(store, HWND::default());
        writer.save(&layout, &Settings::default());
        assert!(writer.commit(&layout, &Settings::default()).is_err());
        assert!(
            writer.finish().is_err(),
            "background failure must survive a rejected commit"
        );
        assert!(!dir.0.join(PENDING).exists());
    }

    #[test]
    fn denied_replace_leaves_last_commit_readable_and_allows_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = Sandbox::new();
        let (mut store, _) = dir.open().unwrap();
        store.save(&example()).unwrap();
        for name in ["layout.bak", "layout.json"] {
            let lock = File::options()
                .read(true)
                .share_mode(0)
                .open(dir.0.join(name))
                .unwrap();
            assert!(store.save(&Layout::default()).is_err());
            drop(lock);
            assert_eq!(dir.open().unwrap().1, Some(example()));
            assert!(fs::read_dir(&dir.0).unwrap().all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".tmp.")));
        }
        store.save(&Layout::default()).unwrap();
        assert_eq!(dir.open().unwrap().1, Some(Layout::default()));
    }
}
