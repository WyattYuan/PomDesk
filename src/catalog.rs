use crate::{
    assets::{Assets, Bitmap, Ready},
    host,
    model::Content,
};
use std::{
    collections::{hash_map::Entry, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        mpsc::{channel, Sender},
        Arc,
    },
};
use std::{rc::Rc, sync::Mutex};
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Foundation::*, Storage::FileSystem::*, System::Threading::*,
        UI::WindowsAndMessaging::PostMessageW,
    },
};

pub struct Listing {
    pub entries: Vec<crate::assets::Record>,
    pub directory: Option<crate::transfer::Identity>,
    pub revision: u64,
    pub failed: bool,
    pub loading: bool,
    token: u64,
}
type Key = (PathBuf, i32);
const MAX_PENDING: usize = 128;
struct PendingIcon {
    token: Arc<u64>,
    preview: Option<Rc<Bitmap>>,
}
struct Icon {
    stale: bool,
    image: Option<Rc<Bitmap>>,
    bytes: usize,
    used: u64,
}
pub struct CatalogUpdate {
    pub availability_changed: bool,
    pub icons_only: bool,
}

pub struct Catalog {
    pub lists: HashMap<PathBuf, Listing>,
    icons: HashMap<Key, Icon>,
    pending: HashMap<Key, PendingIcon>,
    clock: u64,
    bytes: usize,
    workers: Assets,
    watch: Vec<Watcher>,
    notify: isize,
    pub desktop: Vec<PathBuf>,
    pub recent: Option<PathBuf>,
    shortcuts: bool,
}
impl Catalog {
    pub fn new(h: HWND) -> Self {
        Self {
            lists: HashMap::new(),
            icons: HashMap::new(),
            pending: HashMap::new(),
            clock: 0,
            bytes: 0,
            workers: Assets::new(h.0 as isize, host::IMAGES),
            desktop: vec![],
            recent: None,
            shortcuts: false,
            watch: Vec::new(),
            notify: h.0 as isize,
        }
    }
    pub fn sync(&mut self, visible: HashSet<PathBuf>, shortcuts: bool, force: bool) {
        let force = force || shortcuts != self.shortcuts;
        self.shortcuts = shortcuts;
        if force
            || self.lists.len() != visible.len()
            || visible.iter().any(|path| !self.lists.contains_key(path))
        {
            self.watch_paths(visible.iter().cloned().collect());
        }
        self.lists.retain(|p, _| visible.contains(p));
        for path in visible {
            if force || !self.lists.contains_key(&path) {
                self.scan(path)
            }
        }
    }
    fn watch_paths(&mut self, mut paths: Vec<PathBuf>) {
        paths.extend(self.desktop.iter().cloned());
        paths.sort_unstable();
        paths.dedup();
        // The wake event takes the first of 64 Windows wait slots per worker.
        let count = paths.len().div_ceil(63);
        self.watch.truncate(count);
        while self.watch.len() < count {
            let Some(next) = Watcher::new(self.notify) else {
                break;
            };
            self.watch.push(next);
        }
        for (worker, chunk) in self.watch.iter().zip(paths.chunks(63)) {
            worker.replace(chunk.to_vec());
        }
    }
    pub fn scan(&mut self, path: PathBuf) {
        self.clock += 1;
        let entry = self.lists.entry(path.clone()).or_insert_with(|| Listing {
            entries: vec![],
            directory: None,
            revision: 0,
            failed: false,
            loading: false,
            token: 0,
        });
        entry.token = self.clock;
        entry.loading = true;
        let recent = self.recent.as_ref() == Some(&path);
        self.workers.scan(path, self.clock, recent, self.shortcuts);
    }
    pub fn retry(&mut self) {
        let offline: Vec<_> = self
            .lists
            .iter()
            .filter(|(_, l)| l.failed && !l.loading)
            .map(|(p, _)| p.clone())
            .collect();
        if !offline.is_empty() {
            self.watch_paths(self.lists.keys().cloned().collect());
        }
        for path in offline {
            self.scan(path)
        }
    }
    pub fn refresh_changed(&mut self) -> bool {
        let changed: HashSet<_> = self
            .watch
            .iter()
            .flat_map(|worker| std::mem::take(&mut *worker.changed.lock().unwrap()))
            .collect();
        self.pending
            .retain(|(path, _), _| !path.parent().is_some_and(|p| changed.contains(p)));
        for ((path, _), icon) in &mut self.icons {
            if path.parent().is_some_and(|p| changed.contains(p)) {
                icon.stale = true
            }
        }
        let desktop = self.desktop.iter().any(|p| changed.contains(p));
        for path in changed {
            if self.lists.contains_key(&path) {
                self.scan(path)
            }
        }
        desktop
    }
    pub fn invalidate(&mut self) {
        self.icons.clear();
        self.pending.clear();
        self.bytes = 0;
    }
    pub fn files<'a>(&'a self, c: &'a Content) -> &'a [PathBuf] {
        match c {
            Content::Links(v) => v,
            _ => &[],
        }
    }
    pub fn icon(&mut self, path: &Path, pixels: i32) -> Option<&Rc<Bitmap>> {
        self.icon_at_size(path, pixels, pixels).0
    }

    // On a DPI or zoom transition, keep the previous pixels for this exact path
    // until the shell supplies the requested size. The preview lives only with
    // that request and is discarded on invalidation or a directory change.
    pub fn icon_at_size(
        &mut self,
        path: &Path,
        pixels: i32,
        previous: i32,
    ) -> (Option<&Rc<Bitmap>>, bool) {
        let mut key = (path.to_owned(), previous);
        let preview = if previous > 0 && previous != pixels {
            self.icons
                .get(&key)
                .filter(|old| !old.stale)
                .and_then(|old| old.image.clone())
                .or_else(|| self.pending.get(&key)?.preview.clone())
        } else {
            None
        };
        key.1 = pixels;
        self.clock += 1;
        let current = if let Some(entry) = self.icons.get_mut(&key) {
            entry.used = self.clock;
            if !entry.stale {
                return (entry.image.as_ref(), false);
            }
            entry.image.as_ref()
        } else {
            None
        };
        let available = self.pending.len() < MAX_PENDING;
        let request = match self.pending.entry(key) {
            Entry::Occupied(slot) => {
                // A different panel may already be loading this size.
                let pending = slot.into_mut();
                if pending.preview.is_none() {
                    pending.preview = preview;
                }
                pending
            }
            Entry::Vacant(slot) if available => {
                let token = self.workers.icon(path.to_owned(), pixels, self.clock);
                slot.insert(PendingIcon { token, preview })
            }
            Entry::Vacant(_) => return (current, false),
        };
        if current.is_some() {
            (current, false)
        } else {
            (request.preview.as_ref(), request.preview.is_some())
        }
    }
    pub fn idle(&self) -> bool {
        self.pending.is_empty() && self.lists.values().all(|v| !v.loading)
    }
    pub fn icon_count(&self) -> usize {
        self.icons.values().filter(|i| i.image.is_some()).count()
    }
    /// None until the first scan completes. Keep the last result during refresh.
    pub fn available(&self, path: &Path) -> Option<bool> {
        self.lists
            .get(path)
            .filter(|list| list.revision != 0)
            .map(|list| !list.failed)
    }
    /// Directory results affect the layout even when availability stays the same.
    pub fn collect(&mut self) -> CatalogUpdate {
        let mut availability_changed = false;
        let mut listings = false;
        let mut icons = false;
        let mut reconnected = false;
        for event in self.workers.drain() {
            match event {
                Ready::Listing {
                    path,
                    token,
                    directory,
                    result,
                } => {
                    let Some(list) = self.lists.get_mut(&path).filter(|s| s.token == token) else {
                        continue;
                    };
                    listings = true;
                    list.loading = false;
                    availability_changed |= list.revision == 0 || list.failed != result.is_err();
                    reconnected |= list.failed && result.is_ok();
                    list.failed = result.is_err();
                    list.directory = directory;
                    list.entries = result.unwrap_or_default();
                    list.revision = token;
                }
                Ready::Icon {
                    path,
                    pixels,
                    token,
                    result,
                } => {
                    let key = (path, pixels);
                    if self.pending.get(&key).map(|job| *job.token) != Some(token) {
                        continue;
                    }
                    icons = true;
                    self.pending.remove(&key);
                    let image = result.map(Rc::new);
                    let bytes = image.as_ref().map_or(0, |im| im.bgra.len() * 4);
                    self.bytes += bytes;
                    self.clock += 1;
                    if let Some(old) = self.icons.insert(
                        key,
                        Icon {
                            stale: false,
                            image,
                            bytes,
                            used: self.clock,
                        },
                    ) {
                        self.bytes -= old.bytes;
                    }
                }
            }
        }
        if reconnected {
            self.watch_paths(self.lists.keys().cloned().collect());
        }
        CatalogUpdate {
            availability_changed,
            icons_only: icons && !listings,
        }
    }
    // Call only with the union of all visible panels. A single scrolled
    // panel must not cancel requests that another one is waiting for.
    pub fn retain_visible_requests(&mut self, visible: &HashSet<Key>) {
        let was_full = self.pending.len() == MAX_PENDING;
        self.pending.retain(|key, _| visible.contains(key));
        if was_full && self.pending.len() < MAX_PENDING {
            // The last view update can hit the cap before we drop old work.
            // Refill now, even if no more worker callbacks are due.
            for (path, pixels) in visible {
                self.icon(path, *pixels);
            }
        }
    }

    pub fn trim(&mut self, visible: &HashSet<Key>) {
        if self.bytes <= 12 * 1024 * 1024 && self.icons.len() <= 320 {
            return;
        }
        let mut keys: Vec<_> = self
            .icons
            .iter()
            .filter(|(k, _)| !visible.contains(*k))
            .map(|(k, v)| (v.used, k.clone()))
            .collect();
        keys.sort_by_key(|x| x.0);
        for (_, key) in keys {
            if self.bytes <= 10 * 1024 * 1024 && self.icons.len() <= 256 {
                break;
            }
            if let Some(v) = self.icons.remove(&key) {
                self.bytes -= v.bytes
            }
        }
    }
}

#[test]
fn a_full_queue_keeps_both_panels_and_refills_after_scroll() {
    use std::time::{Duration, Instant};
    let mut catalog = Catalog::new(HWND::default());
    let path = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("explorer.exe");
    // Two panels can need the same file at different DPI. Fill the remaining
    // slots without sending the test's fake paths to Shell.
    assert!(catalog.icon(&path, 96).is_none());
    let first = (path.clone(), 96);
    let second = (path.clone(), 48);
    let original = Arc::downgrade(&catalog.pending[&first].token);
    for i in 1..MAX_PENDING {
        catalog.pending.insert(
            (format!("offscreen-{i}").into(), 96),
            PendingIcon {
                token: Arc::new(0),
                preview: None,
            },
        );
    }
    assert!(catalog.icon(&path, 48).is_none());
    assert!(!catalog.pending.contains_key(&second));
    catalog.retain_visible_requests(&HashSet::from([first.clone(), second.clone()]));
    assert_eq!(catalog.pending.len(), 2);
    assert!(Arc::ptr_eq(
        &original.upgrade().unwrap(),
        &catalog.pending[&first].token
    ));
    assert!(catalog.pending.contains_key(&second));

    let start = Instant::now();
    while !catalog.idle() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
        let count = catalog.pending.len();
        let update = catalog.collect();
        assert!(!update.availability_changed);
        assert_eq!(update.icons_only, catalog.pending.len() < count);
    }
    assert!(catalog.icon(&path, 96).is_some());
    assert!(catalog.icon(&path, 48).is_some());
}

#[test]
fn resizing_previews_only_the_unchanged_file_until_its_new_icon_arrives() {
    use std::time::{Duration, Instant};
    let mut catalog = Catalog::new(HWND::default());
    let path = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("explorer.exe");
    let wait = |catalog: &mut Catalog| {
        let start = Instant::now();
        while !catalog.idle() {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
            catalog.collect();
        }
    };
    assert!(catalog.icon(&path, 96).is_none());
    wait(&mut catalog);
    let old = catalog.icon(&path, 96).unwrap().clone();
    assert!(catalog.icon(&path, 48).is_none());
    for (pixels, from) in [(48, 96), (48, 48), (72, 48)] {
        let (icon, preview) = catalog.icon_at_size(&path, pixels, from);
        assert!(preview && Rc::ptr_eq(&old, icon.unwrap()));
    }
    assert!(catalog
        .icon_at_size(&path.with_file_name("notepad.exe"), 48, 96)
        .0
        .is_none());
    catalog.icons.get_mut(&(path.clone(), 96)).unwrap().stale = true;
    assert!(catalog.icon_at_size(&path, 64, 96).0.is_none());
    wait(&mut catalog);
    let (final_image, preview) = catalog.icon_at_size(&path, 48, 96);
    assert!(!preview && !Rc::ptr_eq(&old, final_image.unwrap()));
    // A late result after invalidation cannot repopulate the cache.
    catalog.icon_at_size(&path, 56, 48);
    catalog.invalidate();
    assert!(catalog.icon_at_size(&path, 56, 48).0.is_none());
    wait(&mut catalog);
    assert_eq!(catalog.icon_count(), 1);
}

struct Wake(isize);
impl Wake {
    fn handle(&self) -> HANDLE {
        HANDLE(self.0 as _)
    }
}
impl Drop for Wake {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle());
        }
    }
}
struct Watcher {
    changed: Arc<Mutex<HashSet<PathBuf>>>,
    wake: Arc<Wake>,
    tx: Sender<Option<Vec<PathBuf>>>,
}
impl Drop for Watcher {
    fn drop(&mut self) {
        let _ = self.tx.send(None);
        unsafe {
            let _ = SetEvent(self.wake.handle());
        }
    }
}
impl Watcher {
    fn new(notify: isize) -> Option<Self> {
        let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()).ok()? };
        let wake = Arc::new(Wake(event.0 as isize));
        let flag = wake.clone();
        let (tx, rx) = channel::<Option<Vec<PathBuf>>>();
        let changed = Arc::new(Mutex::new(HashSet::new()));
        let dirty = changed.clone();
        std::thread::spawn(move || unsafe {
            let mut handles = vec![flag.handle()];
            let mut names: Vec<PathBuf> = vec![];
            let clear = |handles: &mut Vec<HANDLE>| {
                for h in handles.drain(1..) {
                    let _ = FindCloseChangeNotification(h);
                }
            };
            loop {
                let n = WaitForMultipleObjects(&handles, false, INFINITE);
                if n == WAIT_FAILED {
                    break;
                }
                let index = n.0 as usize;
                if index == 0 {
                    let Some(paths) = rx.try_iter().last() else {
                        continue;
                    };
                    clear(&mut handles);
                    names.clear();
                    let Some(paths) = paths else { break };
                    for path in paths.into_iter().take(63) {
                        if let Ok(handle) = FindFirstChangeNotificationW(
                            &HSTRING::from(path.as_os_str()),
                            false,
                            FILE_NOTIFY_CHANGE_FILE_NAME
                                | FILE_NOTIFY_CHANGE_DIR_NAME
                                | FILE_NOTIFY_CHANGE_LAST_WRITE
                                | FILE_NOTIFY_CHANGE_ATTRIBUTES,
                        ) {
                            handles.push(handle);
                            names.push(path)
                        }
                    }
                } else if index < handles.len() {
                    let first = dirty.lock().unwrap().insert(names[index - 1].clone());
                    if FindNextChangeNotification(handles[index]).is_err() {
                        let _ = FindCloseChangeNotification(handles.swap_remove(index));
                        names.swap_remove(index - 1);
                    }
                    if first {
                        let _ = PostMessageW(
                            Some(HWND(notify as _)),
                            host::DIR_CHANGED,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                } else {
                    break;
                }
            }
            clear(&mut handles)
        });
        Some(Self { changed, wake, tx })
    }
    fn replace(&self, paths: Vec<PathBuf>) {
        let _ = self.tx.send(Some(paths));
        unsafe {
            let _ = SetEvent(self.wake.handle());
        }
    }
}
