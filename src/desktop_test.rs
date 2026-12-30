use super::*;
use std::{env, fs};
use windows::Win32::{
    Graphics::Gdi::ClientToScreen,
    System::{Com::IDataObject, Ole::*, SystemServices::MODIFIERKEYS_FLAGS},
    UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
};

unsafe fn mock_shell(x: i32) -> HWND {
    CreateWindowExW(
        WS_EX_TOOLWINDOW,
        w!("STATIC"),
        w!("PomDesk test host"),
        WS_POPUP,
        x,
        -8000,
        4096,
        1400,
        None,
        None,
        Some(host::module().unwrap()),
        None,
    )
    .unwrap()
}
unsafe fn screen_point(h: HWND, x: i32, y: i32) -> POINTL {
    let mut p = POINT { x, y };
    ClientToScreen(h, &mut p).ok().unwrap();
    POINTL { x: p.x, y: p.y }
}
unsafe fn send(
    panel: &Panel,
    data: &IDataObject,
    child: bool,
    flags: u32,
) -> (DROPEFFECT, DROPEFFECT) {
    send_with_effects(
        panel,
        data,
        child,
        flags,
        DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK,
    )
}
unsafe fn send_with_effects(
    panel: &Panel,
    data: &IDataObject,
    child: bool,
    flags: u32,
    offered: DROPEFFECT,
) -> (DROPEFFECT, DROPEFFECT) {
    let target = panel.target_for_test(child);
    let p = screen_point(panel.hwnd, 135, 130);
    let mut effect = offered;
    target
        .DragEnter(data, MODIFIERKEYS_FLAGS(1 | flags), p, &mut effect)
        .unwrap();
    let enter = effect;
    effect = offered;
    target
        .DragOver(MODIFIERKEYS_FLAGS(1 | flags), p, &mut effect)
        .unwrap();
    assert_eq!(enter, effect);
    effect = offered;
    target
        .Drop(data, MODIFIERKEYS_FLAGS(flags), p, &mut effect)
        .unwrap();
    (enter, effect)
}
unsafe fn settle(app: &mut Desk) {
    let start = Instant::now();
    loop {
        app.shell_done().unwrap();
        app.job_done().unwrap();
        app.catalog.collect();
        app.paint(None).unwrap();
        let checking = app
            .panels
            .values()
            .any(|p| p.files().pump_selection_checks());
        if !app.files.busy() && app.catalog.idle() && !checking {
            break;
        }
        assert!(
            start.elapsed().as_secs() < 15,
            "timed out waiting for workers"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
fn monitor(name: &str, x: i32, dpi: i32) -> Screen {
    let r = R::new(x, -8000, 1920, 1080);
    Screen {
        name: name.into(),
        area: r,
        full: r,
        dpi,
    }
}
unsafe fn actual_bounds(h: HWND) -> R {
    let mut r = RECT::default();
    GetWindowRect(h, &mut r).unwrap();
    R::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

#[test]
fn isolated_shell_transfers_reconnects_and_restores() {
    unsafe {
        OleInitialize(None).unwrap();
        let hub = host::create_hub(&HSTRING::from("PomDesk test")).unwrap();
        let sample = tempfile::tempdir().unwrap();
        // Windows Shell expands 8.3 aliases in dropped paths. Use the same
        // long path for the lab root before validating drop containment.
        use windows::Win32::Storage::FileSystem::GetLongPathNameW;
        let root = HSTRING::from(sample.path().as_os_str());
        let capacity = GetLongPathNameW(&root, None) as usize;
        assert!(capacity > 0);
        let mut buffer = vec![0; capacity];
        let len = GetLongPathNameW(&root, Some(&mut buffer)) as usize;
        assert!(len > 0 && len < capacity);
        let dir = PathBuf::from(String::from_utf16(&buffer[..len]).unwrap());
        let desktop = dir.join("desktop");
        let storage = dir.join("storage");
        let managed = storage.join("收藏");
        let tab2 = storage.join("项目");
        let mapping = dir.join("mapping");
        for root in [&desktop, &managed, &tab2, &mapping] {
            fs::create_dir_all(root).unwrap();
        }
        let file = desktop.join("样例.txt");
        fs::write(&file, b"unchanged").unwrap();
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(file.as_os_str()), None).unwrap();
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject).unwrap();
        let displays = vec![monitor("primary", 0, 192), monitor("left", -1920, 96)];
        let mut layout = Layout::default();
        let first = layout.add_group(
            displays[0].place(R::new(100, -7880, 640, 400)),
            Tab::new("收藏".into(), Content::Managed(managed.clone())),
        );
        let left = layout.add_group(
            displays[1].place(R::new(-1670, -7800, 400, 300)),
            Tab::new("项目".into(), Content::Managed(tab2.clone())),
        );
        let mapped = layout.add_group(
            displays[0].place(R::new(950, -7930, 640, 440)),
            config::folder(mapping.clone()),
        );
        let (store, _) = Store::open(dir.clone()).unwrap();
        let mut app = Desk::new(
            hub,
            store,
            Some(layout.clone()),
            true,
            Instant::now(),
            displays.clone(),
        )
        .unwrap();
        app.isolated = true;
        app.layout = layout;
        crate::displays::activate(&mut app.layout, &displays);
        app.settings.storage_root = storage.display().to_string();
        app.sync_catalog(true);
        app.screens = displays.clone();
        let root = mock_shell(-1920);
        app.reconcile(Some(root)).unwrap();
        quiet::verify_isolated(&mut app, root);
        let first_handle = app.panels[&first].hwnd;
        assert_eq!(actual_bounds(first_handle), R::new(100, -7880, 640, 400));
        let transfer = MSG {
            hwnd: hub,
            message: host::TRANSFER,
            ..Default::default()
        };
        if env::var_os("POMDESK_TEST_TIMINGS").is_some() {
            measure_drop_feedback(&app.panels[&first], &data);
        }
        // A copy-only sender must keep its original even on the same volume.
        assert_eq!(
            send_with_effects(&app.panels[&first], &data, true, 4, DROPEFFECT_COPY),
            (DROPEFFECT_NONE, DROPEFFECT_NONE)
        );
        assert!(app.inbox.drops.borrow().is_empty());
        assert_eq!(
            send_with_effects(&app.panels[&first], &data, true, 0, DROPEFFECT_COPY),
            (DROPEFFECT_COPY, DROPEFFECT_COPY)
        );
        app.event(&transfer).unwrap();
        settle(&mut app);
        assert_eq!(fs::read(&file).unwrap(), b"unchanged");
        assert_eq!(fs::read(managed.join("样例.txt")).unwrap(), b"unchanged");
        fs::remove_file(managed.join("样例.txt")).unwrap();
        app.sync_catalog(true);
        settle(&mut app);
        assert_eq!(
            send(&app.panels[&first], &data, false, 0),
            (DROPEFFECT_MOVE, DROPEFFECT_NONE)
        );
        assert_eq!(app.inbox.drops.borrow().len(), 1);
        app.event(&transfer).unwrap();
        settle(&mut app);
        let moved = managed.join("样例.txt");
        assert_eq!(app.path(first, 0), Some(moved.clone()));
        assert!(!file.exists());
        let files = app.panels[&first].files();
        let r = crate::native::bounds(files.hwnd(), 0).unwrap();
        assert_eq!(
            app.hit(first, files.area().to_screen(r.center())),
            Hit::Item(0)
        );
        assert!(files.restore_file(&moved));
        let paths = std::slice::from_ref(&moved);
        let selection = files.selection_origins(paths).unwrap();
        assert!(selection.verify(paths).is_ok());
        let original = dir.join("original.txt");
        fs::rename(&moved, &original).unwrap();
        fs::write(&moved, b"unchanged").unwrap();
        assert!(selection.verify(paths).is_err());
        app.sync_catalog(true);
        settle(&mut app);
        assert!(app.panels[&first].files().selected().is_empty());
        fs::remove_file(&moved).unwrap();
        fs::rename(&original, &moved).unwrap();
        app.undo_files();
        settle(&mut app);
        assert_eq!(fs::read(&file).unwrap(), b"unchanged");
        assert!(!moved.exists());
        let key = lexical_path_key(&file).unwrap();
        assert!(app
            .settings
            .loose
            .iter()
            .any(|s| s.split('\0').next() == Some(key.as_str())));
        assert!(
            crate::transfer::pending_returns(&dir.join("transfers"), &desktop)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            send(&app.panels[&mapped], &data, false, 8),
            (DROPEFFECT_COPY, DROPEFFECT_COPY)
        );
        app.event(&transfer).unwrap();
        settle(&mut app);
        assert_eq!(fs::read(mapping.join("样例.txt")).unwrap(), b"unchanged");
        assert_eq!(fs::read(&file).unwrap(), b"unchanged");
        assert_eq!(
            send(&app.panels[&mapped], &data, true, 12),
            (DROPEFFECT_LINK, DROPEFFECT_LINK)
        );
        app.event(&transfer).unwrap();
        settle(&mut app);
        assert!(mapping.join("样例.txt.lnk").exists());
        assert_eq!(
            send(&app.panels[&mapped], &data, true, 8),
            (DROPEFFECT_COPY, DROPEFFECT_COPY)
        );
        let other = dir.join("替换目标");
        fs::create_dir(&other).unwrap();
        let previous = app.layout.group(mapped).unwrap().current().clone();
        app.layout.group_mut(mapped).unwrap().tabs[0] = config::folder(other.clone());
        app.sync_catalog(false);
        settle(&mut app);
        app.event(&transfer).unwrap();
        settle(&mut app);
        assert!(!other.join("样例.txt").exists());
        app.layout.group_mut(mapped).unwrap().tabs[0] = previous;
        app.sync_catalog(false);
        settle(&mut app);
        let saved = app.layout.clone();
        SetWindowPos(
            root,
            None,
            0,
            -8000,
            1920,
            1080,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
        .unwrap();
        app.set_monitors(displays[..1].to_vec());
        app.reconcile(Some(root)).unwrap();
        assert_eq!(actual_bounds(first_handle), R::new(100, -7880, 640, 400));
        assert_eq!(
            actual_bounds(app.panels[&left].hwnd),
            R::new(500, -7600, 800, 600)
        );
        assert_eq!(app.panels[&left].screen, 0);
        assert_eq!(app.layout, saved);
        DestroyWindow(root).unwrap();
        app.reconcile(None).unwrap();
        assert!(app.panels.is_empty());
        assert!(!IsWindow(Some(first_handle)).as_bool());
        let root = mock_shell(-1920);
        app.set_monitors(displays.clone());
        app.reconcile(Some(root)).unwrap();
        app.reconcile(Some(root)).unwrap();
        assert_eq!(app.panels.len(), 3);
        assert_eq!(
            actual_bounds(app.panels[&left].hwnd),
            R::new(-1670, -7800, 400, 300)
        );
        assert_eq!(
            send(&app.panels[&left], &data, false, 8),
            (DROPEFFECT_COPY, DROPEFFECT_COPY)
        );
        app.event(&transfer).unwrap();
        settle(&mut app);
        let left_file = tab2.join("样例.txt");
        assert_eq!(app.path(left, 0), Some(left_file.clone()));
        assert_eq!(fs::read(&file).unwrap(), b"unchanged");
        for expected in [true, false, true] {
            app.action(left, Hit::Blank, Point::default(), Action::Lock)
                .unwrap();
            assert_eq!(
                crate::store::read_settings(&dir)
                    .unwrap()
                    .style(left)
                    .locked,
                expected
            );
        }
        let second = tab2.join("第二项.txt");
        fs::write(&second, b"two").unwrap();
        fs::File::options()
            .write(true)
            .open(&second)
            .unwrap()
            .set_modified(fs::metadata(&left_file).unwrap().modified().unwrap())
            .unwrap();
        app.sync_catalog(true);
        settle(&mut app);
        let files = app.panels[&left].files();
        files.select_all();
        assert_eq!(files.selected(), vec![0, 1]);
        let paths = app.selection_paths(left, 1);
        assert!(paths.contains(&left_file) && paths.contains(&second));
        let verbs = crate::file_menu::inspect(&paths).unwrap();
        assert!(verbs.split(',').any(|v| v == "copy"));
        files.clear();
        assert!(files.selected().is_empty());
        verify_manual_and_dates(&mut app, left);
        app.writer.commit(&app.layout, &app.settings).unwrap();
        crate::history::manual(&dir, &app.layout, &app.settings).unwrap();
        let saved_id = crate::history::list(&dir, &app.layout, &app.settings)
            .unwrap()
            .into_iter()
            .find(|e| e.manual)
            .unwrap()
            .id;
        let before = app.layout.clone();
        app.layout.remove_group(left);
        app.changed(before).unwrap();
        assert!(!app.settings.boxes.contains_key(&left));
        app.action(0, Hit::Blank, Point::default(), Action::Undo)
            .unwrap();
        app.writer.commit(&app.layout, &app.settings).unwrap();
        assert!(
            crate::store::read_settings(&dir)
                .unwrap()
                .style(left)
                .locked
        );
        let (restored, settings) = crate::history::restore(
            &dir,
            &app.layout,
            &app.settings,
            &saved_id,
            app.default_storage().as_deref(),
        )
        .unwrap();
        assert_eq!(restored, app.layout);
        assert_eq!(settings, app.settings);
        let original = app.layout.clone();
        let child = mapping.join("文件夹");
        fs::create_dir(&child).unwrap();
        app.scroll.insert(mapped, 3);
        app.go(mapped, Go::Enter(child.clone())).unwrap();
        assert!(app.catalog.lists.contains_key(&child));
        app.go(mapped, Go::Back).unwrap();
        assert_eq!(app.scroll.get(&mapped), Some(&3));
        assert_eq!(app.layout, original);
        settle(&mut app);
        let panel = &app.panels[&mapped];
        assert_eq!(
            panel.files().paths_at(&panel.files().selected()),
            vec![child.clone()]
        );
        app.go(mapped, Go::Back).unwrap();
        assert_eq!(app.directory(mapped, 0), Some(mapping.clone()));
        app.go(mapped, Go::Enter(child.clone())).unwrap();
        app.append_tab(mapped, config::links("B"));
        app.action(mapped, Hit::Tab(0), Point::default(), Action::Detach)
            .unwrap();
        let detached = app.layout.groups.last().unwrap();
        assert_eq!(app.navigation.current(detached, 0, &mapping), child);
        assert_eq!(app.layout.group(mapped).unwrap().current().title, "B");
        app.action(0, Hit::Blank, Point::default(), Action::Undo)
            .unwrap();
        assert_eq!(app.layout.group(mapped).unwrap().tabs.len(), 2);
        assert_eq!(fs::read(&file).unwrap(), b"unchanged");
        fs::remove_dir(child).unwrap();
        let extra = desktop.join("第二份.txt");
        let retained = desktop.join("留下.txt");
        fs::write(&extra, b"extra").unwrap();
        fs::write(&retained, b"remain").unwrap();
        app.preview_candidates(false).unwrap();
        settle(&mut app);
        assert!(app.files.preview.is_some());
        assert!(!storage.join("文档").exists());
        assert_eq!(fs::read(&file).unwrap(), b"unchanged");
        app.submit_collection(vec![
            file.display().to_string(),
            extra.display().to_string(),
        ])
        .unwrap();
        settle(&mut app);
        assert!(storage.join("文档").join("样例.txt").is_file());
        assert!(storage.join("文档").join("第二份.txt").is_file());
        assert!(retained.is_file());
        app.undo_files();
        settle(&mut app);
        assert_eq!(fs::read(&file).unwrap(), b"unchanged");
        assert_eq!(fs::read(&extra).unwrap(), b"extra");
        assert!(app.files.last.contains("成功 2 项"));
        let legacy_name = "原来的作业";
        let legacy = Tab::new(
            legacy_name.into(),
            Content::Links(vec![file.clone(), extra.clone()]),
        );
        let legacy_id = app
            .layout
            .add_group(app.layout.group(mapped).unwrap().rect.clone(), legacy);
        app.sync_catalog(false);
        settle(&mut app);
        assert_eq!(app.path(legacy_id, 0), None);
        let legacy_grid = app.panels[&legacy_id].targets().grid.clone().unwrap();
        let [preview, keep] = legacy_grid.recovery.unwrap();
        assert_eq!(legacy_grid.hit(preview.center()), Hit::PreviewLegacy);
        assert_eq!(legacy_grid.hit(keep.center()), Hit::KeepDesktop);
        let collect = |app: &mut Desk, path: &Path| {
            app.preview_candidates(true).unwrap();
            settle(app);
            assert!(!storage
                .join(legacy_name)
                .join(path.file_name().unwrap())
                .exists());
            app.submit_collection(vec![path.display().to_string()])
                .unwrap();
            settle(app);
        };
        let groups = app.layout.groups.len();
        collect(&mut app, &file);
        assert_eq!(
            fs::read(storage.join(legacy_name).join("样例.txt")).unwrap(),
            b"unchanged"
        );
        assert_eq!(
            app.layout.group(legacy_id).unwrap().current().content,
            Content::Links(vec![extra.clone()])
        );
        assert_eq!(app.layout.groups.len(), groups + 1);
        collect(&mut app, &extra);
        assert_eq!(app.layout.groups.len(), groups);
        assert_eq!(
            app.layout.group(legacy_id).unwrap().current().content,
            Content::Managed(storage.join(legacy_name))
        );
        assert_eq!(app.pages[&legacy_id].paths().len(), 2);
        assert!(retained.exists());
        app.undo_files();
        settle(&mut app);
        assert!(extra.is_file());
        app.preview_candidates(false).unwrap();
        settle(&mut app);
        let previous = dir.join("held");
        fs::rename(storage.join("文档"), &previous).unwrap();
        fs::create_dir(storage.join("文档")).unwrap();
        assert!(app
            .submit_collection(vec![retained.display().to_string()])
            .is_err());
        assert_eq!(fs::read(&retained).unwrap(), b"remain");
        fs::remove_dir(storage.join("文档")).unwrap();
        fs::rename(previous, storage.join("文档")).unwrap();
        app.preview_candidates(false).unwrap();
        settle(&mut app);
        let dragged = crate::transfer::Origins::capture(std::slice::from_ref(&retained)).unwrap();
        fs::rename(&retained, dir.join("original")).unwrap();
        fs::write(&retained, b"replacement").unwrap();
        app.submit_collection(vec![retained.display().to_string()])
            .unwrap();
        settle(&mut app);
        assert_eq!(fs::read(&retained).unwrap(), b"replacement");
        assert!(app.files.last.contains("成功 0 项"));
        let leave_id = app.layout.add_group(
            app.layout.group(mapped).unwrap().rect.clone(),
            Tab::new(
                "不迁移".into(),
                Content::Links(vec![
                    retained.clone(),
                    desktop.join("失效.txt"),
                    dir.join("original"),
                ]),
            ),
        );
        let untouched =
            crate::rules::desktop_items(&desktop, std::slice::from_ref(&retained)).unwrap();
        let key = format!(
            "{}\0{}",
            lexical_path_key(&retained).unwrap(),
            untouched[0].1.text()
        );
        assert!(!app.settings.loose.contains(&key));
        app.keep_desktop(leave_id).unwrap();
        assert!(app.settings.loose.contains(&key));
        // Reject a stale drop before a legacy empty tab is converted to storage.
        app.place(
            Some(Dest {
                id: leave_id,
                tab: 0,
                before: 0,
                over: None,
                heading: false,
                tab_bar: false,
            }),
            vec![retained.clone()],
            crate::ole::Keys::internal(false, false, false, false),
            dragged,
        )
        .unwrap();
        assert!(!storage.join("不迁移").exists());
        assert_eq!(
            app.layout.group(leave_id).unwrap().current().content,
            Content::Links(vec![])
        );
        assert_eq!(fs::read(&retained).unwrap(), b"replacement");
        let mut next = app.settings.clone();
        next.recent = true;
        app.apply_settings(app.layout.clone(), next, false).unwrap();
        let recent = app
            .layout
            .groups
            .iter()
            .find(|g| matches!(g.current().content, Content::Recent))
            .unwrap()
            .id;
        let mut off = app.settings.clone();
        off.boxes.entry(recent).or_default().locked = Some(true);
        off.custom_fonts.entry(recent).or_default().label = Some("Arial".into());
        off.recent = false;
        app.apply_settings(app.layout.clone(), off, false).unwrap();
        assert!(app.layout.group(recent).is_none());
        assert!(app.settings.references_exist(&app.layout));
        app.writer.commit(&app.layout, &app.settings).unwrap();
        app.writer.finish().unwrap();
        assert_eq!(Store::open(dir.clone()).unwrap().1.unwrap(), app.layout);
        drop(app);
        verify_background_commands(hub, root, &dir.join("file-ops"), &displays);
        verify_double_clicks(hub, root, &dir.join("click-input"), &displays);
        verify_default_storage(hub, &dir.join("default-storage"), &displays);
        replay_after_interrupted_return(hub, &dir.join("replay"), &displays);
        drop(item);
        drop(data);
        DestroyWindow(root).unwrap();
        host::destroy_hub(hub);
        OleUninitialize();
        sample.close().unwrap();
    }
}

unsafe fn verify_background_commands(hub: HWND, root: HWND, dir: &Path, screens: &[Screen]) {
    use super::{activity::Scope, shell::Work};
    use crate::transfer::Origins;
    use std::{sync::mpsc, time::Duration};
    let slow = dir.join("usb");
    let fast = dir.join("local");
    fs::create_dir_all(&slow).unwrap();
    fs::create_dir_all(&fast).unwrap();
    let held = slow.join("copy.txt");
    let before = fast.join("before.txt");
    let after = fast.join("after.txt");
    let other = fast.join("other.txt");
    for name in [&held, &before, &other] {
        fs::write(name, b"original").unwrap();
    }
    let mut layout = Layout::default();
    layout.add_group(
        screens[0].place(R::new(10, -7960, 500, 360)),
        config::folder(slow.clone()),
    );
    let id = layout.add_group(
        screens[1].place(R::new(-1500, -7870, 500, 360)),
        config::folder(fast.clone()),
    );
    let (store, _) = Store::open(dir.to_owned()).unwrap();
    let mut app = Desk::new(
        hub,
        store,
        Some(layout),
        true,
        Instant::now(),
        screens.to_vec(),
    )
    .unwrap();
    app.isolated = true;
    app.reconcile(Some(root)).unwrap();
    settle(&mut app);

    // No sleeps decide whether the UI is responsive. The first worker cannot
    // finish until a different box has processed input and a real Shell rename.
    let (started, ready) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let timeout = Duration::from_secs(15);
    app.shell_work(Work::Probe(
        held.clone(),
        Box::new(move |owner| {
            started
                .send((std::thread::current().id(), owner.0 as isize))
                .unwrap();
            wait.recv_timeout(timeout).unwrap();
        }),
    ));
    let (thread, owner) = ready.recv_timeout(timeout).unwrap();
    assert_ne!(thread, std::thread::current().id());
    assert_ne!(owner, hub.0 as isize);
    assert!(app.files.busy() && app.files.overlaps(&Scope::paths([slow.as_path()])));
    app.request_exit();
    assert!(!app.exit);
    app.shell_work(Work::Delete(
        vec![held.clone()],
        Origins::capture(std::slice::from_ref(&held)).unwrap(),
        true,
    ));
    let view = app.panels[&id].files();
    assert!(view.restore_file(&before));
    let proof = view.edit_proof(before.clone()).unwrap();
    app.shell_work(Work::Rename {
        edit: proof,
        name: "after.txt".into(),
        isolated: true,
    });
    assert!(app.files.overlaps(&Scope::paths([after.as_path()])));
    assert!(app.panels[&id].files().restore_file(&other));
    let timer = Instant::now();
    let mut frames = 0;
    let mut msg = MSG::default();
    loop {
        app.paint(Some(id)).unwrap();
        frames += 1;
        if PeekMessageW(
            &mut msg,
            Some(hub),
            host::SHELL_DONE,
            host::SHELL_DONE,
            PM_REMOVE,
        )
        .as_bool()
        {
            app.event(&msg).unwrap();
            if !app.files.overlaps(&Scope::paths([after.as_path()])) {
                break;
            }
        }
        assert!(
            timer.elapsed() < timeout,
            "background rename did not finish"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    println!(
        "shell-busy: {frames} repaints, parallel rename in {:?}",
        timer.elapsed()
    );
    assert!(app.files.shell.busy());
    assert_eq!(fs::read(&held).unwrap(), b"original");
    assert_eq!(fs::read(&after).unwrap(), b"original");
    assert!(!before.exists());
    release.send(()).unwrap();
    settle(&mut app);
    let view = app.panels[&id].files();
    assert_eq!(
        view.paths_at(&view.selected()),
        std::slice::from_ref(&other)
    );

    // A path may be replaced between selection and asynchronous execution.
    let ids = view
        .selection_origins(std::slice::from_ref(&other))
        .unwrap();
    fs::rename(&other, fast.join("saved.txt")).unwrap();
    fs::write(&other, b"replacement").unwrap();
    app.shell_work(Work::Delete(vec![other.clone()], ids, true));
    app.sync_catalog(true);
    settle(&mut app);
    assert_eq!(fs::read(&other).unwrap(), b"replacement");
    assert!(app.panels[&id].files().selected().is_empty());
    let ids = Origins::capture(std::slice::from_ref(&after)).unwrap();
    app.shell_work(Work::Delete(vec![after.clone()], ids, true));
    settle(&mut app);
    assert!(!after.exists());
    assert_eq!(fs::read(&other).unwrap(), b"replacement");
    assert!(!app.files.busy());
    let expected = app.catalog.lists[&fast].directory.unwrap();
    fs::create_dir(fast.join("新建文件夹")).unwrap();
    app.shell_work(Work::NewFolder {
        id,
        tab: 0,
        dir: fast.clone(),
        expected: Some(expected),
        epoch: app.input_epoch,
    });
    // User activity before completion must prevent automatic rename from
    // taking focus in a box the user has left.
    let key = MSG {
        hwnd: app.panels[&id].files().hwnd(),
        message: WM_KEYDOWN,
        wParam: WPARAM(VK_F5.0 as usize),
        ..Default::default()
    };
    assert!(app.input(id, &key).unwrap());
    settle(&mut app);
    assert!(fast.join("新建文件夹 (2)").is_dir());
    assert!(app.pending_edit.is_empty());
    assert!(!app.panels[&id].files().manipulating());
    app.shell_work(Work::NewFolder {
        id,
        tab: 0,
        dir: slow.clone(),
        expected: Some(expected),
        epoch: app.input_epoch,
    });
    settle(&mut app);
    assert!(!slow.join("新建文件夹").exists());
    app.writer.finish().unwrap();
}

unsafe fn verify_title_gestures(app: &mut Desk, id: u64) {
    let panel = &app.panels[&id];
    let frame = panel.rect;
    let title = Point::new(240, 30);
    assert_eq!(app.hit(id, title), Hit::Title);
    let press = |p: Point, message| MSG {
        hwnd: panel.hwnd,
        message,
        wParam: WPARAM(usize::from(message != WM_LBUTTONUP)),
        lParam: LPARAM((p.x | (p.y << 16)) as isize),
        ..Default::default()
    };
    let down = press(title, WM_LBUTTONDOWN);
    let up = press(title, WM_LBUTTONUP);
    let start = frame.to_screen(title);
    let undo = app.undo.len();
    assert!(app.input(id, &down).unwrap());
    let threshold = app.drag.as_ref().unwrap().pending_threshold.unwrap();
    for pt in [start, Point::new(start.x + threshold.x - 1, start.y)] {
        app.drag_move(pt).unwrap();
        assert_eq!(app.panels[&id].rect, frame);
        assert!(app.drag.as_ref().unwrap().pending_threshold.is_some());
        assert!(!app.assist.visible());
    }
    assert!(app.input(id, &up).unwrap());
    assert!(app.drag.is_none() && app.undo.len() == undo);
    // Once the cursor reaches the work-area edge, snapping and Escape must still work.
    app.input(id, &down).unwrap();
    app.drag_move(Point::new(title.x + 1, start.y)).unwrap();
    assert!(app.assist.visible());
    assert_eq!(app.panels[&id].rect.x, 0);
    app.cancel();
    settle(app);
    assert!(!app.assist.visible());
    assert_eq!(app.panels[&id].rect, frame);
    println!("title press=quiet jitter=quiet edge=snapped cancel=restored");
}

unsafe fn verify_drag_threshold(app: &mut Desk, id: u64, index: usize) {
    let path = app.path(id, index).unwrap();
    let view = app.panels[&id].files();
    assert!(view.restore_file(&path));
    let tile = crate::native::bounds(view.hwnd(), index).unwrap();
    let origin = view.area().to_screen(tile.center());
    let cursor = app.panels[&id].rect.to_screen(origin);
    for right in [false, true] {
        app.first_click = Some((id, path.clone()));
        app.begin_files(id, index, origin, right, cursor).unwrap();
        let threshold = app.drag.as_ref().unwrap().pending_threshold.unwrap();
        assert!(app.drag_hint.is_none());
        // Only one axis has to cross the threshold, including an exact boundary.
        let to = if right {
            Point::new(cursor.x, cursor.y + threshold.y)
        } else {
            Point::new(cursor.x + threshold.x, cursor.y)
        };
        app.drag_move(to).unwrap();
        assert!(app.drag.as_ref().unwrap().pending_threshold.is_none());
        assert!(app.drag_hint.is_some() && app.first_click.is_none());
        app.cancel();
        assert!(app.drag.is_none() && app.drag_hint.is_none());
        assert!(!app.files.busy() && path.is_dir());
    }
    println!("deliberate left/right drag=armed cancel=restored");
}

unsafe fn verify_double_clicks(hub: HWND, root: HWND, dir: &Path, displays: &[Screen]) {
    let (store, _) = Store::open(dir.to_owned()).unwrap();
    let source = if let Some(path) = env::var_os("POMDESK_READONLY_MAP") {
        PathBuf::from(path)
    } else {
        let sample = dir.join("folders");
        for i in 1..=15 {
            fs::create_dir_all(sample.join(format!("示例目录{i:02}"))).unwrap();
        }
        sample
    };
    let mut layout = Layout::default();
    let id = layout.add_group(
        displays[0].place(R::new(100, -7880, 1212, 640)),
        config::folder(source.clone()),
    );
    let mut app = Desk::new(
        hub,
        store,
        Some(layout),
        true,
        Instant::now(),
        displays.to_vec(),
    )
    .unwrap();
    app.isolated = true;
    app.sync_catalog(true);
    app.reconcile(Some(root)).unwrap();
    settle(&mut app);
    verify_title_gestures(&mut app, id);
    if env::var_os("POMDESK_READONLY_MAP").is_none() {
        verify_drag_threshold(&mut app, id, 12);
    }
    let probes = if let Ok(targets) = env::var("POMDESK_READONLY_NAMES") {
        targets
            .split(';')
            .map(|name| {
                app.pages[&id]
                    .paths()
                    .iter()
                    .position(|p| p == &source.join(name))
                    .unwrap()
            })
            .collect::<Vec<_>>()
    } else {
        vec![7, 11, 12, 13]
    };
    for index in probes {
        let target = app.path(id, index).unwrap();
        let view = app.panels[&id].files();
        let hwnd = view.hwnd();
        let tile = crate::native::bounds(hwnd, index).unwrap();
        let p = Point::new(tile.center().x, tile.y + 70);
        println!(
            "click index={index} file={} area={:?} tile={tile:?} point={p:?}",
            target.file_name().unwrap().to_string_lossy(),
            view.area()
        );
        assert_eq!(crate::native::hit(hwnd, p), Some(index));
        let mouse = |message| MSG {
            hwnd,
            message,
            wParam: WPARAM(usize::from(message != WM_LBUTTONUP)),
            lParam: LPARAM((p.x | (p.y << 16)) as isize),
            ..Default::default()
        };
        assert_eq!(view.press_point(p), p);
        let origin = view.area().to_screen(p);
        let cursor = app.panels[&id].rect.to_screen(origin);
        let down = mouse(WM_LBUTTONDOWN);
        assert!(!app.input(id, &down).unwrap());
        for m in [WM_MOUSEMOVE, WM_LBUTTONUP] {
            let next = mouse(m);
            PostMessageW(Some(hwnd), next.message, next.wParam, next.lParam).unwrap();
        }
        DispatchMessageW(&down);
        let mut pending = MSG::default();
        while PeekMessageW(
            &mut pending,
            Some(hwnd),
            WM_MOUSEFIRST,
            WM_MOUSELAST,
            PM_REMOVE,
        )
        .as_bool()
        {
            DispatchMessageW(&pending);
        }
        let mut notified = false;
        while let Some(event) = app.panels[&id].files().pop() {
            if let crate::native::Event::Drag(i, at, right) = event {
                assert_eq!((i, at, right), (index, origin, false));
                notified = true;
            }
        }
        // A posted mouse message in a hidden window has the user's unrelated
        // screen cursor in MSG.pt. Exercise the notification with the actual
        // stationary client point even if comctl32 does not send it this time.
        app.begin_files(id, index, origin, false, cursor).unwrap();
        let threshold = app.drag.as_ref().unwrap().pending_threshold.unwrap();
        let jitter = Point::new(cursor.x + threshold.x - 1, cursor.y + threshold.y - 1);
        app.drag_move(jitter).unwrap();
        assert!(app.drag_hint.is_none() && app.preview.is_none() && app.first_click.is_some());
        app.finish_drag(jitter, 0).unwrap();
        assert!(app.drag.is_none() && !app.files.busy());
        println!("native_drag={notified} stationary_and_jitter=ignored threshold={threshold:?}");
        assert_eq!(app.directory(id, 0).unwrap(), source);
        assert!(app.input(id, &mouse(WM_LBUTTONDBLCLK)).unwrap());
        assert_eq!(app.directory(id, 0).unwrap(), target);
        println!("opened=true drop=false");
        settle(&mut app);
        let panel = &app.panels[&id];
        let folder = panel
            .targets()
            .grid
            .as_ref()
            .unwrap()
            .folder
            .unwrap()
            .center();
        assert_eq!(app.hit(id, folder), Hit::Folder);
        assert_eq!(host::cursor_id(Hit::Folder), IDC_HAND);
        let mut event = MSG {
            hwnd: panel.hwnd,
            lParam: LPARAM((folder.x | (folder.y << 16)) as isize),
            ..Default::default()
        };
        for message in [WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, WM_LBUTTONUP] {
            event.message = message;
            event.wParam = WPARAM(usize::from(message != WM_LBUTTONUP));
            assert!(app.input(id, &event).unwrap());
            assert!(app.drag.is_none() && !app.layout.group(id).unwrap().folded);
            assert_eq!(app.directory(id, 0).unwrap(), target);
        }
        app.go(id, Go::Back).unwrap();
        settle(&mut app);
    }
    assert!(!app.files.busy());
    app.writer.finish().unwrap();
}

unsafe fn verify_manual_and_dates(app: &mut Desk, id: u64) {
    let original = app.pages[&id].paths().to_vec();
    assert_eq!(original.len(), 2);
    let moved = vec![original[1].clone()];
    let dest = Dest {
        id,
        tab: 0,
        before: 0,
        over: Some(0),
        heading: false,
        tab_bar: false,
    };
    let origins = crate::transfer::Origins::capture(&moved).unwrap();
    let keys = crate::ole::Keys::internal(false, false, false, false);
    app.place(Some(dest), moved, keys, origins).unwrap();
    settle(app);
    assert_eq!(app.path(id, 0).as_ref(), Some(&original[1]));
    assert_eq!(app.path(id, 1).as_ref(), Some(&original[0]));
    assert!(original.iter().all(|p| p.is_file()));
    app.action(id, Hit::Blank, Point::default(), Action::Dates)
        .unwrap();
    settle(app);
    assert_eq!(app.pages[&id].sections.len(), 1);
    let files = app.panels[&id].files();
    let h = files.hwnd();
    let first = crate::native::bounds(h, 1).unwrap();
    assert!(
        (27..=32).contains(&first.y),
        "unexpected date row {first:?}"
    );
    assert_eq!(crate::native::hit(h, first.center()), Some(1));
    assert_eq!(
        crate::native::hit(h, Point::new(first.center().x, 12)),
        None
    );
    assert!(files.restore_file(&original[1]));
    files.edit_label(1, false);
    let editor = HWND(
        SendMessageW(
            h,
            windows::Win32::UI::Controls::LVM_GETEDITCONTROL,
            None,
            None,
        )
        .0 as _,
    );
    assert!(!editor.is_invalid());
    let editor_y = actual_bounds(editor).y - actual_bounds(h).y;
    assert!(
        editor_y > first.y && editor_y < first.y + first.h,
        "editor top {editor_y} vs {first:?}"
    );
    SendMessageW(
        h,
        windows::Win32::UI::Controls::LVM_CANCELEDITLABEL,
        None,
        None,
    );
    files.clear();
    for visible in [0, 2] {
        let files = app.panels[&id].files();
        assert_eq!(files.section_at(Point::new(10, 8)), Some(0));
        let h = files.hwnd();
        let p = LPARAM(10 | (8 << 16));
        SendMessageW(h, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(p));
        SendMessageW(h, WM_LBUTTONUP, Some(WPARAM(0)), Some(p));
        app.file_events().unwrap();
        settle(app);
        assert_eq!(app.pages[&id].sections[0].2, visible == 0);
        let files = app.panels[&id].files();
        files.select_all();
        assert_eq!(files.selected().len(), visible);
        assert!(files.selected().iter().all(|&i| app.path(id, i).is_some()));
        files.clear();
    }
    app.action(id, Hit::Blank, Point::default(), Action::Dates)
        .unwrap();
    settle(app);
    assert_eq!(app.path(id, 0).as_ref(), Some(&original[1]));
}

unsafe fn verify_default_storage(hub: HWND, dir: &Path, displays: &[Screen]) {
    let desktop = dir.join("desktop");
    let root = dir.join("PomDeskFiles");
    let file = desktop.join("默认位置.txt");
    fs::create_dir_all(&desktop).unwrap();
    fs::write(&file, b"kept").unwrap();
    let (store, _) = Store::open(dir.to_owned()).unwrap();
    let mut layout = Layout::default();
    let label = "原有分类";
    layout.add_group(
        displays[0].place(R::new(10, -7980, 420, 360)),
        Tab::new(label.into(), Content::Links(vec![file.clone()])),
    );
    let mut app = Desk::new(
        hub,
        store,
        Some(layout),
        true,
        Instant::now(),
        displays.to_vec(),
    )
    .unwrap();
    app.isolated = true;
    settle(&mut app);
    assert_eq!(app.default_storage().as_deref(), Some(root.as_path()));
    assert!(!root.exists());
    app.preview_candidates(true).unwrap();
    settle(&mut app);
    assert!(!root.exists());
    assert!(app.submit_collection(Vec::new()).is_err());
    assert!(!root.exists());
    app.preview_candidates(true).unwrap();
    settle(&mut app);
    // Another folder claimed the name after preview. Do not silently adopt it.
    fs::create_dir(&root).unwrap();
    assert!(app
        .submit_collection(vec![file.display().to_string()])
        .is_err());
    assert_eq!(fs::read(&file).unwrap(), b"kept");
    fs::remove_dir(&root).unwrap();
    app.preview_candidates(true).unwrap();
    settle(&mut app);
    app.submit_collection(vec![file.display().to_string()])
        .unwrap();
    settle(&mut app);
    let destination = root.join(label).join("默认位置.txt");
    assert_eq!(fs::read(&destination).unwrap(), b"kept");
    assert!(!file.exists());
    assert!(app.settings.storage_root.is_empty());
    let backup = dir.join("sample-config.json");
    crate::history::export(&app.layout, &app.settings, &backup).unwrap();
    crate::history::import(dir, &app.settings, &backup, Some(&root)).unwrap();
    let imported = crate::history::list(dir, &app.layout, &app.settings)
        .unwrap()
        .into_iter()
        .find(|entry| entry.manual)
        .unwrap();
    let (restored, _) =
        crate::history::restore(dir, &app.layout, &app.settings, &imported.id, Some(&root))
            .unwrap();
    assert!(restored
        .groups
        .iter()
        .flat_map(|g| &g.tabs)
        .any(|t| matches!(&t.content, Content::Managed(p) if p == &root.join(label))));
    app.undo_files();
    settle(&mut app);
    assert_eq!(fs::read(&file).unwrap(), b"kept");
    app.writer.commit(&app.layout, &app.settings).unwrap();
    app.writer.finish().unwrap();
    drop(app);
    let previous = dir.join("detached");
    // Drop requests asynchronous watcher shutdown. Windows can still hold a
    // child directory open briefly, preventing the parent from being renamed.
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match fs::rename(&root, &previous) {
            Ok(()) => break,
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => panic!("failed to detach {}: {e}", root.display()),
        }
    }
    let (store, saved) = Store::open(dir.to_owned()).unwrap();
    let mut app = Desk::new(hub, store, saved, true, Instant::now(), displays.to_vec()).unwrap();
    app.isolated = true;
    settle(&mut app);
    assert!(app.preview_candidates(false).is_err());
    assert!(!root.exists());
    let custom = dir.join("user-selected");
    app.settings.storage_root = custom.display().to_string();
    assert!(app.preview_candidates(false).is_err());
    assert!(!custom.exists() && !root.exists());
    fs::create_dir(&custom).unwrap();
    let tab = app.create_managed("自选位置").unwrap();
    assert_eq!(tab.root(), Some(custom.join("自选位置").as_path()));
    assert!(!root.exists());
    app.layout = Layout::default();
    app.settings.storage_root.clear();
    let tab = app.create_managed("新盒子").unwrap();
    assert_eq!(tab.root(), Some(root.join("新盒子").as_path()));
    assert!(root.join("新盒子").is_dir());
    let other = app.create_managed("新盒子").unwrap();
    assert_eq!(other.root(), Some(root.join("新盒子 (2)").as_path()));
    app.writer.finish().unwrap();
}

unsafe fn replay_after_interrupted_return(hub: HWND, dir: &Path, displays: &[Screen]) {
    use crate::transfer::{self, Action, Conflict, Request, Status};
    let desktop = dir.join("desktop");
    let storage = dir.join("storage");
    let docs = storage.join("文档");
    let journal = dir.join("transfers");
    fs::create_dir_all(&desktop).unwrap();
    fs::create_dir_all(&docs).unwrap();
    let write = |name: &str| {
        let path = desktop.join(name);
        fs::write(&path, name).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        path
    };
    let file = write("归还.txt");
    let fresh = write("收纳.txt");
    let mut layout = Layout::default();
    layout.add_group(
        displays[0].place(R::new(10, -7980, 450, 360)),
        Tab::new("文档".into(), Content::Managed(docs.clone())),
    );
    let (mut store, _) = Store::open(dir.to_owned()).unwrap();
    let mut settings = store.settings().clone();
    settings.storage_root = storage.display().to_string();
    settings.rules.startup = true;
    settings.rules.realtime = true;
    for rule in &mut settings.rules.entries {
        rule.automatic = true;
    }
    store.save_pair(&layout, &settings).unwrap();
    drop(store);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let request = Request {
        source: file.clone(),
        destination: docs.clone(),
        action: Action::Move,
    };
    assert_eq!(
        transfer::execute(&journal, &[request], Conflict::Skip, &stop)[0].status,
        Status::Done
    );
    assert_eq!(
        transfer::undo_last(&journal, Conflict::Skip, &stop)[0].status,
        Status::Done
    );
    // The process died after the undo was recorded but before updating the settings.
    let ticket = transfer::pending_returns(&journal, &desktop).unwrap();
    assert_eq!(ticket.items.len(), 1);
    let exclusion = format!(
        "{}\0{}",
        lexical_path_key(&file).unwrap(),
        ticket.items[0].1.text()
    );
    for attempt in 0..2 {
        let (store, saved) = Store::open(dir.to_owned()).unwrap();
        assert_eq!(store.settings().loose.contains(&exclusion), attempt == 1);
        let mut app =
            Desk::new(hub, store, saved, true, Instant::now(), displays.to_vec()).unwrap();
        app.isolated = true;
        if attempt == 0 {
            // A Shell launch must not collect files even with startup rules enabled.
            let arrange = crate::desktop_menu::command("--arrange-desktop").unwrap();
            app.start_desktop(Some(arrange)).unwrap();
            settle(&mut app);
            assert_eq!(fs::read_to_string(&fresh).unwrap(), "收纳.txt");
        }
        app.start_desktop(None).unwrap();
        settle(&mut app);
        assert!(app.settings.loose.contains(&exclusion));
        assert!(transfer::pending_returns(&journal, &desktop)
            .unwrap()
            .is_empty());
        assert_eq!(fs::read_to_string(&file).unwrap(), "归还.txt");
        assert!(!fresh.exists());
        assert_eq!(
            fs::read_to_string(docs.join("收纳.txt")).unwrap(),
            "收纳.txt"
        );
        if attempt == 1 {
            // A different file reusing the same name must not inherit the exclusion.
            fs::rename(&file, dir.join("saved.txt")).unwrap();
            write("归还.txt");
            app.watch_desktop(false);
            settle(&mut app);
            assert!(!file.exists());
            assert!(docs.join("归还.txt").is_file());
            if env::var_os("POMDESK_TEST_TIMINGS").is_some() {
                app.settings.rules.realtime = false;
                app.settings.rules.startup = false;
                app.sync_catalog(false);
                settle(&mut app);
                measure_rules(&mut app, &desktop);
            }
        }
        app.writer.finish().unwrap();
    }
}

fn timings(name: &str, mut us: Vec<u128>) {
    us.sort_unstable();
    println!(
        "TIMING name={name} n={} median_us={} p95_us={} max_us={}",
        us.len(),
        us[us.len() / 2],
        us[(us.len() * 95).div_ceil(100) - 1],
        us.last().unwrap()
    );
}

unsafe fn measure_drop_feedback(panel: &Panel, data: &IDataObject) {
    let mut samples = Vec::new();
    let target = panel.target_for_test(true);
    let point = screen_point(panel.hwnd, 135, 130);
    for _ in 0..60 {
        let mut effect = DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK;
        let start = Instant::now();
        target
            .DragEnter(data, MODIFIERKEYS_FLAGS(1), point, &mut effect)
            .unwrap();
        target
            .DragOver(MODIFIERKEYS_FLAGS(1), point, &mut effect)
            .unwrap();
        samples.push(start.elapsed().as_micros());
        assert_eq!(effect, DROPEFFECT_MOVE);
        target.DragLeave().unwrap();
    }
    timings("ole_enter_over", samples);
}

unsafe fn measure_rules(app: &mut Desk, desktop: &Path) {
    let mut samples = Vec::new();
    for i in 0..1000 {
        fs::write(desktop.join(format!("文档{i:04}.txt")), b"sample").unwrap();
    }
    for _ in 0..25 {
        let start = Instant::now();
        app.preview_candidates(false).unwrap();
        while app.files.busy() {
            app.job_done().unwrap();
            if app.files.busy() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(start.elapsed().as_secs() < 20);
        }
        samples.push(start.elapsed().as_micros());
        assert!(app.files.preview.is_some());
    }
    assert_eq!(fs::read_dir(desktop).unwrap().count(), 1000);
    timings("manual_preview_1000", samples);
}
