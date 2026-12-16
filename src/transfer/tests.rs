use super::*;
use std::{fs, os::windows::fs::OpenOptionsExt, sync::atomic::AtomicUsize};

struct Fixture {
    root: PathBuf,
    from: PathBuf,
    to: PathBuf,
    log: PathBuf,
}

static ACTIVE: AtomicBool = AtomicBool::new(false);

impl Fixture {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"));
        let lab = if workspace.ends_with("transfer-lab") {
            workspace.to_owned()
        } else {
            workspace.join("target/transfer-lab")
        };
        fs::create_dir_all(&lab).unwrap();
        let root = lab.join(format!(
            "case-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let from = root.join("from");
        let to = root.join("to");
        let log = root.join("history");
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        Self {
            root,
            from,
            to,
            log,
        }
    }

    fn request(&self, name: &str, action: Action) -> Request {
        Request {
            source: self.from.join(name),
            destination: self.to.clone(),
            action,
        }
    }

    fn run(&self, name: &str, action: Action) -> Outcome {
        execute(
            &self.log,
            &[self.request(name, action)],
            Conflict::Skip,
            &ACTIVE,
        )
        .remove(0)
    }

    fn undo(&self) -> Outcome {
        undo_last(&self.log, Conflict::Skip, &ACTIVE).remove(0)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn move_copy_and_link_can_reuse_a_name_after_undo() {
    use windows::Win32::{
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED, STGM_READ,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    };
    use windows_core::{Interface, HSTRING};
    let f = Fixture::new();
    let name = "测试 文件.txt";
    let src = f.from.join(name);
    fs::write(&src, b"hello").unwrap();
    assert!(same_volume(&src, &f.to));
    for action in [Action::Move, Action::Copy, Action::Link] {
        let out = f.run(name, action);
        assert_eq!(out.status, Status::Done, "{out:?}");
        assert_eq!(src.exists(), action != Action::Move);
        if action == Action::Link {
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                link.cast::<IPersistFile>()
                    .unwrap()
                    .Load(&HSTRING::from(out.target.as_path()), STGM_READ)
                    .unwrap();
                let mut name = [0u16; 1024];
                link.GetPath(&mut name, std::ptr::null_mut(), 0).unwrap();
                let end = name.iter().position(|c| *c == 0).unwrap();
                assert_eq!(
                    PathBuf::from(String::from_utf16(&name[..end]).unwrap()),
                    src
                );
                drop(link);
                CoUninitialize();
            }
        } else {
            assert_eq!(fs::read(&out.target).unwrap(), b"hello");
        }
        assert!(recover(&f.log).is_empty());
        assert_eq!(f.undo().status, Status::Done);
        assert!(!out.target.exists());
        assert_eq!(fs::read(&src).unwrap(), b"hello");
        assert!(undo_last(&f.log, Conflict::Skip, &ACTIVE).is_empty());
    }
}

#[test]
fn conflicts_same_folder_and_cancellation_are_distinct() {
    let f = Fixture::new();
    fs::write(f.from.join("a.txt"), "selected").unwrap();
    fs::write(f.from.join("b"), "other").unwrap();
    fs::write(f.to.join("a.txt"), "existing").unwrap();
    let mut same = f.request("a.txt", Action::Move);
    same.destination = f.from.clone();
    assert_eq!(
        execute(&f.log, &[same], Conflict::KeepBoth, &ACTIVE)[0].status,
        Status::Unchanged
    );
    assert_eq!(f.run("a.txt", Action::Move).status, Status::Skipped);
    let batch = [
        f.request("a.txt", Action::Move),
        f.request("b", Action::Move),
    ];
    assert!(execute(&f.log, &batch, Conflict::Cancel, &ACTIVE)
        .iter()
        .all(|o| o.status == Status::Cancelled));
    assert!(
        execute(&f.log, &batch, Conflict::KeepBoth, &AtomicBool::new(true))
            .iter()
            .all(|o| o.status == Status::Cancelled)
    );
    assert!(f.from.join("b").exists());
    let out = execute(&f.log, &batch, Conflict::KeepBoth, &ACTIVE);
    assert_eq!(out[0].target, f.to.join("a (2).txt"));
    assert_eq!(fs::read(f.to.join("a.txt")).unwrap(), b"existing");
    fs::write(f.from.join("a.txt"), "new").unwrap();
    let undo = undo_last(&f.log, Conflict::Skip, &ACTIVE);
    assert_eq!(undo[0].status, Status::Done);
    assert_eq!(undo[1].status, Status::Skipped);
    let retry = undo_last(&f.log, Conflict::KeepBoth, &ACTIVE);
    assert_eq!(retry.len(), 1);
    assert_eq!(fs::read(f.from.join("a (2).txt")).unwrap(), b"selected");
    assert_eq!(fs::read(f.from.join("a.txt")).unwrap(), b"new");
}

#[test]
fn never_undo_an_identical_replacement_or_modified_content() {
    let f = Fixture::new();
    for name in ["replaced", "edited", "untouched"] {
        fs::write(f.from.join(name), b"old").unwrap();
    }
    let batch = ["replaced", "edited", "untouched"].map(|name| f.request(name, Action::Copy));
    assert!(execute(&f.log, &batch, Conflict::Skip, &ACTIVE)
        .iter()
        .all(|o| o.status == Status::Done));
    let path = f.to.join("replaced");
    fs::rename(&path, f.root.join("original")).unwrap();
    fs::copy(f.root.join("original"), &path).unwrap();
    let edited = f.to.join("edited");
    let mtime = edited.metadata().unwrap().modified().unwrap();
    fs::write(&edited, b"new").unwrap();
    File::options()
        .write(true)
        .open(&edited)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let undo = undo_last(&f.log, Conflict::Skip, &ACTIVE);
    assert_eq!(undo.iter().filter(|o| o.status == Status::Done).count(), 1);
    assert!(!f.to.join("untouched").exists());
    assert_eq!(fs::read(path).unwrap(), b"old");
    assert_eq!(fs::read(edited).unwrap(), b"new");
    assert_eq!(undo_last(&f.log, Conflict::Skip, &ACTIVE).len(), 2);
}

#[test]
fn refuse_new_directory_children_and_identical_replaced_members() {
    let f = Fixture::new();
    fs::create_dir_all(f.from.join("folder/sub")).unwrap();
    fs::write(f.from.join("folder/sub/old"), "hello").unwrap();
    assert_eq!(f.run("folder", Action::Copy).status, Status::Done);
    let sub = f.to.join("folder/sub");
    fs::write(sub.join("added"), "mine").unwrap();
    assert_eq!(f.undo().status, Status::Failed);
    assert_eq!(fs::read(sub.join("added")).unwrap(), b"mine");
    fs::remove_file(sub.join("added")).unwrap();
    fs::rename(sub.join("old"), f.root.join("original")).unwrap();
    fs::copy(f.root.join("original"), sub.join("old")).unwrap();
    assert_eq!(f.undo().status, Status::Failed);
    assert!(sub.join("old").exists());
}

#[test]
fn unsafe_targets_and_locked_files_do_not_mutate_the_source() {
    let f = Fixture::new();
    fs::create_dir_all(f.from.join("folder/sub")).unwrap();
    let mut req = f.request("folder", Action::Copy);
    for path in [
        f.from.join("folder"),
        f.from.join("FOLDER/sub"),
        f.from.join("folder/sub/.."),
    ] {
        req.destination = path;
        assert_eq!(
            execute(&f.log, &[req.clone()], Conflict::KeepBoth, &ACTIVE)[0].status,
            Status::Failed
        );
    }
    let busy = f.from.join("busy");
    fs::write(&busy, "busy").unwrap();
    let lock = File::options()
        .read(true)
        .share_mode(0)
        .open(&busy)
        .unwrap();
    assert_eq!(f.run("busy", Action::Move).status, Status::Failed);
    drop(lock);
    assert_eq!(fs::read(&busy).unwrap(), b"busy");
    assert!(!f.to.join("busy").exists());
    assert_eq!(f.run("busy:stream", Action::Copy).status, Status::Failed);
    assert!(recover(&f.log).is_empty());
}

#[test]
fn parent_replacement_blocks_undo_even_when_the_file_is_unchanged() {
    let f = Fixture::new();
    fs::write(f.from.join("a"), b"original").unwrap();
    assert_eq!(f.run("a", Action::Move).status, Status::Done);
    fs::rename(&f.from, f.root.join("old")).unwrap();
    fs::create_dir(&f.from).unwrap();
    assert_eq!(f.undo().status, Status::Failed);
    assert!(f.to.join("a").exists());
    assert!(!f.from.join("a").exists());
}

#[test]
fn undo_keeps_the_last_surviving_copy() {
    let f = Fixture::new();
    fs::write(f.from.join("doc"), b"version one").unwrap();
    assert_eq!(f.run("doc", Action::Copy).status, Status::Done);
    fs::write(f.from.join("doc"), b"version two").unwrap();
    assert_eq!(f.undo().status, Status::Failed);
    fs::remove_file(f.from.join("doc")).unwrap();
    assert_eq!(f.undo().status, Status::Failed);
    assert_eq!(fs::read(f.to.join("doc")).unwrap(), b"version one");
}

#[test]
fn dispatch_checks_original_identity_for_every_selected_path() {
    let f = Fixture::new();
    let paths = [f.from.join("one"), f.from.join("two")];
    fs::write(&paths[0], "old").unwrap();
    fs::write(&paths[1], "other").unwrap();
    let origins = Origins::capture(&paths).unwrap();
    fs::rename(&paths[0], f.root.join("old")).unwrap();
    fs::write(&paths[0], "replacement").unwrap();
    fs::write(f.from.join("third"), "unselected").unwrap();
    let batch = ["one", "two", "third"].map(|name| f.request(name, Action::Move));
    let out = execute_checked(&f.log, &batch, Conflict::Skip, &ACTIVE, &origins);
    assert_eq!(out[0].status, Status::Failed);
    assert_eq!(out[1].status, Status::Done);
    assert_eq!(out[2].status, Status::Failed);
    assert_eq!(fs::read(&paths[0]).unwrap(), b"replacement");
    assert_eq!(fs::read(f.to.join("two")).unwrap(), b"other");
    assert_eq!(fs::read(f.from.join("third")).unwrap(), b"unselected");
}

#[test]
fn checked_dispatch_rejects_an_existing_directory_replaced_after_preview() {
    let f = Fixture::new();
    let request = f.request("sample.txt", Action::Move);
    fs::write(&request.source, "preserved").unwrap();
    let mut origins = Origins::capture(std::slice::from_ref(&request.source)).unwrap();
    origins.pin_directory(&f.to).unwrap();
    let original = f.root.join("original");
    fs::rename(&f.to, &original).unwrap();
    fs::create_dir(&f.to).unwrap();
    assert!(origins.pin_directory(&f.to).is_err());
    let execute = || {
        execute_checked(
            &f.log,
            std::slice::from_ref(&request),
            Conflict::Skip,
            &ACTIVE,
            &origins,
        )
    };
    assert_eq!(execute()[0].status, Status::Failed);
    assert_eq!(fs::read(&request.source).unwrap(), b"preserved");
    assert!(fs::read_dir(&f.to).unwrap().next().is_none());
    fs::remove_dir(&f.to).unwrap();
    fs::rename(&original, &f.to).unwrap();
    assert_eq!(execute()[0].status, Status::Done);
    assert_eq!(fs::read(f.to.join("sample.txt")).unwrap(), b"preserved");
}

#[test]
fn verified_copy_then_remove_includes_streams_and_empty_subdirectories() {
    let f = Fixture::new();
    fs::create_dir_all(f.from.join("folder/sub/empty")).unwrap();
    fs::write(f.from.join("folder/sub/file"), b"payload").unwrap();
    fs::write(f.from.join("folder/sub/file:extra"), b"additional data").unwrap();
    let journal = Journal::open(&f.log).unwrap();
    let source = f.from.join("folder");
    let target = f.to.join("folder");
    let mut plan = Plan {
        action: Action::Move,
        source: source.clone(),
        target: target.clone(),
        source_id: win::identity(&win::open(&source, true, false).unwrap()).unwrap(),
        from: Directory::lock(&f.from, false).unwrap().id(),
        to: Directory::lock(&f.to, false).unwrap().id(),
    };
    let mut record = Record::begin(journal.path(1, 0), plan.clone()).unwrap();
    // Route through verified copy on a single test volume.
    plan.to.volume ^= 1;
    let mut out = Outcome::new(&source, target.clone(), Action::Move);
    run(&mut record, &mut out, &plan, None, &ACTIVE).unwrap();
    assert_eq!(out.status, Status::Done, "{out:?}");
    assert!(!source.exists());
    assert!(target.join("sub/empty").is_dir());
    assert_eq!(fs::read(target.join("sub/file")).unwrap(), b"payload");
    assert_eq!(
        fs::read(target.join("sub/file:extra")).unwrap(),
        b"additional data"
    );
    drop(journal);
    assert_eq!(f.undo().status, Status::Done);
    assert_eq!(
        fs::read(source.join("sub/file:extra")).unwrap(),
        b"additional data"
    );
}

#[test]
fn recovery_reconciles_publication_but_never_resumes_a_delete() {
    let f = Fixture::new();
    let source = f.from.join("file");
    let target = f.to.join("file");
    fs::write(&source, "hello").unwrap();
    assert_eq!(f.run("file", Action::Move).status, Status::Done);
    let journal = Journal::open(&f.log).unwrap();
    let mut record = journal.records().unwrap().next().unwrap().1.unwrap();
    let State::Done(stamp) = record.state else {
        panic!()
    };
    record
        .update(State::Running { ready: Some(stamp) })
        .unwrap();
    drop(journal);
    fs::write(&source, "unrelated").unwrap();
    for _ in 0..2 {
        assert_eq!(recover(&f.log)[0].status, Status::Incomplete);
        assert_eq!(fs::read(&source).unwrap(), b"unrelated");
        assert_eq!(fs::read(&target).unwrap(), b"hello");
    }
    fs::rename(&source, f.root.join("unrelated")).unwrap();
    assert!(recover(&f.log).is_empty());
    assert!(recover(&f.log).is_empty());
    assert_eq!(f.undo().status, Status::Done);
    assert_eq!(fs::read(&source).unwrap(), b"hello");
}

#[test]
fn a_concurrent_new_child_stops_removal_before_any_file_is_deleted() {
    let f = Fixture::new();
    let folder = f.from.join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("first"), b"original").unwrap();
    let snapshot = Tree::read(&folder, Access::Remove, &ACTIVE).unwrap();
    fs::write(folder.join("later"), b"new file").unwrap();
    assert!(snapshot.remove().is_err());
    assert_eq!(fs::read(folder.join("first")).unwrap(), b"original");
    assert_eq!(fs::read(folder.join("later")).unwrap(), b"new file");
}

#[test]
fn concurrent_target_creation_never_replaces_an_unrelated_file() {
    let f = Fixture::new();
    let source = f.from.join("doc");
    let target = f.to.join("doc");
    fs::write(&source, b"selected").unwrap();
    let snapshot = Tree::read(&source, Access::Rename, &ACTIVE).unwrap();
    fs::write(&target, b"raced").unwrap();
    assert!(snapshot.publish(&target).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"raced");
    assert_eq!(fs::read(&source).unwrap(), b"selected");
}

#[test]
fn corrupt_or_unavailable_history_prevents_further_mutations() {
    let f = Fixture::new();
    fs::write(f.from.join("a"), "original").unwrap();
    let locked = Journal::open(&f.log).unwrap();
    assert_eq!(f.run("a", Action::Move).status, Status::Failed);
    assert!(f.from.join("a").exists());
    drop(locked);
    assert_eq!(f.run("a", Action::Move).status, Status::Done);
    let record = fs::read_dir(&f.log)
        .unwrap()
        .map(|p| p.unwrap().path())
        .find(|p| p.extension().is_some_and(|s| s == "json"))
        .unwrap();
    fs::write(&record, b"{").unwrap();
    assert_eq!(recover(&f.log)[0].status, Status::Incomplete);
    assert_eq!(f.undo().status, Status::Incomplete);
    assert_eq!(fs::read(record).unwrap(), b"{");
    assert!(f.to.join("a").exists());
}

#[test]
fn recover_an_interrupted_undo_without_repeating_it() {
    let f = Fixture::new();
    let target = f.to.join("doc");
    fs::write(f.from.join("doc"), "hello").unwrap();
    assert_eq!(f.run("doc", Action::Copy).status, Status::Done);
    let journal = Journal::open(&f.log).unwrap();
    let mut record = journal.records().unwrap().next().unwrap().1.unwrap();
    let State::Done(stamp) = record.state else {
        panic!()
    };
    record.update(State::Removing(stamp)).unwrap();
    drop(journal);
    fs::remove_file(&target).unwrap();
    assert!(recover(&f.log).is_empty());
    fs::write(&target, b"another file").unwrap();
    assert!(undo_last(&f.log, Conflict::Skip, &ACTIVE).is_empty());
    assert_eq!(fs::read(target).unwrap(), b"another file");
}

#[test]
fn undo_does_not_skip_a_newer_shell_operation() {
    let f = Fixture::new();
    for name in ["first", "second"] {
        fs::write(f.from.join(name), name).unwrap();
    }
    assert_eq!(f.run("first", Action::Move).status, Status::Done);
    mark_shell_change(&f.log).unwrap();
    assert_eq!(f.undo().status, Status::Skipped);
    assert!(f.to.join("first").is_file());
    assert_eq!(f.run("second", Action::Move).status, Status::Done);
    assert_eq!(f.undo().status, Status::Done);
    assert!(f.from.join("second").is_file());
    assert_eq!(f.undo().status, Status::Skipped);
    assert!(f.to.join("first").is_file());
}

#[test]
fn held_selection_matches_subsets_but_not_same_name_replacements() {
    let f = Fixture::new();
    let paths = [f.from.join("a"), f.from.join("b")];
    for path in &paths {
        fs::write(path, b"item").unwrap();
    }
    let origins = Origins::capture(&paths).unwrap();
    fs::rename(&paths[1], f.from.join("old")).unwrap();
    fs::write(&paths[1], b"item").unwrap();
    origins.verify(&paths[..1]).unwrap();
    assert!(origins.verify(&paths[1..]).is_err());
}

#[test]
fn returns_survive_restart_and_undo_uses_the_actual_conflict_name() {
    let f = Fixture::new();
    let empty = pending_returns(&f.log, &f.from).unwrap();
    assert!(empty.is_empty());
    acknowledge_returns(&f.log, empty).unwrap();
    assert!(!f.log.exists());
    let original = f.from.join("doc.txt");
    fs::write(&original, "original").unwrap();
    assert_eq!(f.run("doc.txt", Action::Move).status, Status::Done);
    let stale = pending_returns(&f.log, &f.from).unwrap();
    assert!(!stale.is_empty() && stale.items.is_empty());
    fs::write(&original, "new").unwrap();
    let restored = f.from.join("doc (2).txt");
    let undo = undo_last(&f.log, Conflict::KeepBoth, &ACTIVE);
    assert_eq!(undo[0].target, restored);
    assert_eq!(undo[0].status, Status::Done);
    // A late acknowledgement of the forward move cannot consume the undo.
    acknowledge_returns(&f.log, stale).unwrap();
    let id = identity(&win::open(&restored, true, false).unwrap()).unwrap();
    for _ in 0..2 {
        assert!(recover(&f.log).is_empty());
        let pending = pending_returns(&f.log, &f.from).unwrap();
        assert_eq!(pending.items, [(restored.clone(), id)]);
    }
    let first = pending_returns(&f.log, &f.from).unwrap();
    let second = pending_returns(&f.log, &f.from).unwrap();
    acknowledge_returns(&f.log, first).unwrap();
    acknowledge_returns(&f.log, second).unwrap();
    assert!(pending_returns(&f.log, &f.from).unwrap().is_empty());
    assert_eq!(fs::read(original).unwrap(), b"new");
    assert_eq!(fs::read(restored).unwrap(), b"original");
}

#[test]
fn recovered_move_is_delivered_once_and_never_protects_a_replacement() {
    let f = Fixture::new();
    let target = f.to.join("sample");
    fs::write(f.from.join("sample"), "original").unwrap();
    assert_eq!(f.run("sample", Action::Move).status, Status::Done);
    let snapshot = pending_returns(&f.log, &f.to).unwrap();
    let returned = snapshot.items.clone();
    assert_eq!(returned.len(), 1);
    acknowledge_returns(&f.log, snapshot).unwrap();
    assert!(recover(&f.log).is_empty());
    // A pre-upgrade Done record with no receipt cannot resurrect old choices.
    assert!(pending_returns(&f.log, &f.to).unwrap().is_empty());
    let journal = Journal::open(&f.log).unwrap();
    let mut record = journal.records().unwrap().next().unwrap().1.unwrap();
    let State::Done(stamp) = record.state else {
        panic!()
    };
    record
        .update(State::Running { ready: Some(stamp) })
        .unwrap();
    drop(journal);
    assert!(recover(&f.log).is_empty());
    assert_eq!(pending_returns(&f.log, &f.to).unwrap().items, returned);
    fs::rename(&target, f.to.join("other")).unwrap();
    fs::write(&target, "original").unwrap();
    let stale = pending_returns(&f.log, &f.to).unwrap();
    assert!(stale.items.is_empty() && !stale.is_empty());
    acknowledge_returns(&f.log, stale).unwrap();
    assert!(pending_returns(&f.log, &f.to).unwrap().is_empty());
    assert!(target.exists());
}

#[test]
fn acknowledging_overlapping_batches_preserves_new_returns() {
    let f = Fixture::new();
    let pending = || pending_returns(&f.log, &f.to).unwrap();
    let send = |name: &str| {
        fs::write(f.from.join(name), name).unwrap();
        assert_eq!(f.run(name, Action::Move).status, Status::Done);
    };
    send("one");
    let old = pending();
    send("two");
    let both = pending();
    assert_eq!(both.items.len(), 2);
    acknowledge_returns(&f.log, old).unwrap();
    let remaining = pending();
    assert_eq!(remaining.items.len(), 1);
    assert_eq!(remaining.items[0].0, f.to.join("two"));
    send("three");
    acknowledge_returns(&f.log, both).unwrap();
    acknowledge_returns(&f.log, remaining).unwrap();
    assert_eq!(pending().items.len(), 1);
    assert_eq!(pending().items[0].0, f.to.join("three"));
}

#[test]
fn interrupted_return_recovers_the_published_name_after_conflict_resolution() {
    let f = Fixture::new();
    let original = f.from.join("file");
    fs::write(&original, "first").unwrap();
    assert_eq!(f.run("file", Action::Move).status, Status::Done);
    let old = pending_returns(&f.log, &f.from).unwrap();
    acknowledge_returns(&f.log, old).unwrap();
    fs::write(&original, "later").unwrap();
    let restored = f.from.join("file (2)");
    let journal = Journal::open(&f.log).unwrap();
    let mut record = journal.records().unwrap().next().unwrap().1.unwrap();
    let State::Done(stamp) = record.state else {
        panic!()
    };
    record
        .update(State::Returning {
            stamp,
            target: restored.clone(),
            ready: Some(stamp),
        })
        .unwrap();
    fs::rename(f.to.join("file"), &restored).unwrap();
    drop(journal);
    assert!(recover(&f.log).is_empty());
    let pending = pending_returns(&f.log, &f.from).unwrap();
    assert_eq!(pending.items, [(restored, stamp.id)]);
    acknowledge_returns(&f.log, pending).unwrap();
    assert!(recover(&f.log).is_empty());
    assert!(pending_returns(&f.log, &f.from).unwrap().is_empty());
}

#[test]
fn agent_stops_on_a_late_conflict_without_overwriting_or_starting_the_next_move() {
    let f = Fixture::new();
    let requests =
        ["first.txt", "second.txt", "third.txt"].map(|name| f.request(name, Action::Move));
    let files = requests
        .iter()
        .map(|r| r.source.clone())
        .collect::<Vec<_>>();
    for file in &files {
        fs::write(file, b"input").unwrap();
    }
    let mut ids = Origins::capture(&files).unwrap();
    ids.pin_directory(&f.to).unwrap();
    fs::write(f.to.join("second.txt"), b"existing").unwrap();
    let results = execute_plan(&f.log, &requests, &ACTIVE, &ids);
    assert_eq!(results[0].status, Status::Done);
    assert_eq!(results[1].status, Status::Skipped);
    assert_eq!(results[2].status, Status::Cancelled);
    assert_eq!(fs::read(f.to.join("second.txt")).unwrap(), b"existing");
    assert!(files[1].exists() && files[2].exists());
}
