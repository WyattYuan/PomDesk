//! QA snapshots only. Never sends system input.
use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

fn click(win: &mut Window, cx: &mut App, x: f32, y: f32) {
    let position = point(px(x), px(y));
    win.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            ..Default::default()
        }),
        cx,
    );
    win.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    win.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    win.refresh();
    win.draw(cx).clear(cx);
}

fn picture(window: &mut Window, cx: &mut App, name: &str) {
    window.refresh();
    window.draw(cx).clear(cx);
    let frame = window.render_to_image().unwrap();
    frame.save(format!("{name}.png")).unwrap();
}

// Capture the separate menu surface before the desktop compositor applies blur.
pub(super) fn capture_native_menu(win: &mut Window, cx: &mut App, new_box: bool) {
    let Some(dir) = std::env::var_os("POMDESK_CAPTURE_MENU") else {
        return;
    };
    if std::env::args_os().any(|a| a == "--lab") {
        let kind = if new_box { "new" } else { "more" };
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(win).unwrap().as_raw()
        else {
            return;
        };
        let hwnd = HWND(handle.hwnd.get() as _);
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let mut client = RECT::default();
        unsafe { GetClientRect(hwnd, &mut client).unwrap() }
        let file = format!("{kind}-{dpi}.png");
        win.refresh();
        win.draw(cx).clear(cx);
        let frame = win.render_to_image().unwrap();
        assert_eq!(
            frame.dimensions(),
            (client.right as u32, client.bottom as u32)
        );
        assert!((win.scale_factor() * 96. - dpi as f32).abs() < 0.01);
        let viewport = win.viewport_size();
        for (length, physical) in [
            (viewport.width, client.right),
            (viewport.height, client.bottom),
        ] {
            assert!((f32::from(length) * win.scale_factor() - physical as f32).abs() < 1.);
        }
        frame
            .save(std::path::PathBuf::from(dir).join(file))
            .unwrap();
    }
}

fn resize_hidden(hwnd: HWND, width: i32, height: i32) {
    unsafe {
        assert!(!IsWindowVisible(hwnd).as_bool());
        let mut rect = RECT::default();
        let mut client = RECT::default();
        GetWindowRect(hwnd, &mut rect).unwrap();
        GetClientRect(hwnd, &mut client).unwrap();
        let dpi = GetDpiForWindow(hwnd) as i32;
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            width * dpi / 96 + rect.right - rect.left - client.right,
            height * dpi / 96 + rect.bottom - rect.top - client.bottom,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE,
        )
        .unwrap();
    }
}

// Dispatch to the hidden GPUI window itself. The coordinates below are DIP.
async fn management_check(
    h: AnyWindowHandle,
    editor: &Entity<Editor>,
    prefix: &str,
    cx: &mut AsyncApp,
) {
    use boxes::BoxCommand;
    use std::time::Duration;
    let (left, right) = h
        .update(cx, |_, win, cx| {
            editor.update(cx, |e, cx| e.show(Page::Manage, win, cx));
            win.draw(cx).clear(cx);
            let width: f32 = win.viewport_size().width.into();
            let pad = layout::page_padding(width);
            (225. + pad, width - pad)
        })
        .unwrap();

    h.update(cx, |_, win, cx| {
        click(win, cx, right - 62., 190.);
        let e = editor.read(cx);
        assert!(e.box_detail() && e.scope == Some(1) && e.page == Page::Style);
        picture(win, cx, &format!("{prefix}-box"));
        click(win, cx, left + 65., 132.);
        let e = editor.read(cx);
        assert!(e.box_detail() && e.page == Page::Interaction && e.scope == Some(1));
        picture(win, cx, &format!("{prefix}-box-interaction"));
        click(win, cx, left + 15., 81.);
        let e = editor.read(cx);
        assert!(e.page == Page::Manage && e.scope.is_none());
        assert!(!e.box_commands(Some(1)).contains(&BoxCommand::Reconnect));
        assert!(e.box_commands(Some(1)).contains(&BoxCommand::Open));
        assert!(!e.box_commands(Some(2)).contains(&BoxCommand::Remap));
        let mut info = e.box_info.clone();
        let item = info.get_mut(&4).unwrap();
        item.offline = true;
        item.can_open = false;
        editor.update(cx, |e, cx| {
            e.receive(CommandToEditor::BoxInfo(info), win, cx);
            let choices = e.box_commands(Some(4));
            assert!(
                choices.contains(&BoxCommand::Reconnect) && !choices.contains(&BoxCommand::Open)
            );
            e.boxes[2].1 = "项目和课程资料归档".repeat(9);
            e.mappings.insert(
                3,
                format!(r"D:\项目\{}\工作区", "VisualDesignArchive".repeat(6)),
            );
        });
        win.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: point(px(right - 62.), px(320.)),
                ..Default::default()
            }),
            cx,
        );
        picture(win, cx, &format!("{prefix}-manage-long"));
    })
    .unwrap();

    // Open all types from their real buttons, then click outside or choose Rename.
    for (action, x, y) in [
        ("new", right - 52., 132.),
        ("multi", right - 16., 255.),
        ("offline", right - 16., 385.),
        ("more", right - 16., 190.),
    ] {
        h.update(cx, |_, win, cx| {
            click(win, cx, x, y);
            assert!(editor.read(cx).box_popup.is_some(), "open {action}");
            picture(win, cx, &format!("{prefix}-manage-{action}"));
            if action == "more" {
                click(win, cx, x - 85., y + 40.);
            } else {
                click(win, cx, left + 28., 78.);
            }
        })
        .unwrap();
        for _ in 0..40 {
            cx.background_executor()
                .timer(Duration::from_millis(25))
                .await;
            if h.update(cx, |_, _, cx| editor.read(cx).box_popup.is_none())
                .unwrap()
            {
                break;
            }
        }
        h.update(cx, |_, win, cx| {
            let e = editor.read(cx);
            assert!(e.box_popup.is_none(), "dismiss {action}");
            if action == "more" {
                assert!(matches!(e.dialog, Some(Dialog::Rename(1))));
                assert_eq!(e.text(Field::Rename, cx), "Active");
                picture(win, cx, &format!("{prefix}-manage-rename"));
                editor.update(cx, |e, cx| {
                    e.boxes[2].1 = "Workspace".into();
                    e.mappings.insert(3, r"D:\Workspace".into());
                    let item = e.box_info.get_mut(&4).unwrap();
                    item.offline = false;
                    item.can_open = true;
                    e.show(Page::Manage, win, cx);
                });
            } else {
                assert!(e.dialog.is_none());
            }
            win.draw(cx).clear(cx);
        })
        .unwrap();
    }
}

fn key(win: &mut Window, cx: &mut App, key: &'static str) {
    win.dispatch_event(
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        }),
        cx,
    );
    win.refresh();
    win.draw(cx).clear(cx);
}

fn drag_pointer(win: &mut Window, cx: &mut App, action: &str, x: f32, y: f32) {
    let position = point(px(x), px(y));
    let input = match action {
        "down" => PlatformInput::MouseDown(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        "up" => PlatformInput::MouseUp(MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        _ => PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: (action == "move").then_some(MouseButton::Left),
            ..Default::default()
        }),
    };
    win.dispatch_event(input, cx);
    win.refresh();
    win.draw(cx).clear(cx);
}

fn start_drag(win: &mut Window, cx: &mut App, row: usize, end: f32) -> f32 {
    let x = 225. + layout::page_padding(win.viewport_size().width.into()) + 14.;
    let start = 214. + row as f32 * 42.;
    for (op, y) in [
        ("hover", start),
        ("down", start),
        ("move", start + 7.),
        ("move", end),
    ] {
        drag_pointer(win, cx, op, x, y);
    }
    x
}

async fn interaction_check(
    h: AnyWindowHandle,
    editor: &Entity<Editor>,
    prefix: &str,
    cx: &mut AsyncApp,
) {
    use std::time::Duration;
    h.update(cx, |_, win, cx| {
        editor.update(cx, |e, cx| {
            e.show(Page::Backups, win, cx);
            e.backups = Some(
                (0..4)
                    .map(|n| BackupInfo {
                        id: n.to_string(),
                        date: format!("2026-12-1{}  12:00", 5 - n),
                        displays: "2 个显示器".into(),
                        manual: n == 0,
                        boxes: vec![[0, 0, 300, 230], [350, 0, 320, 270], [0, 275, 560, 350]],
                        added: vec![],
                        removed: vec![],
                        moved: vec![],
                    })
                    .collect(),
            );
            e.hosted = true;
        });
        picture(win, cx, &format!("{prefix}-backups-history"));
        editor.update(cx, |e, cx| {
            e.hosted = false;
            e.backups = None;
            e.show(Page::General, win, cx);
        });
        win.refresh();
        win.draw(cx).clear(cx);
        key(win, cx, "ctrl-f");
        assert!(
            editor
                .read(cx)
                .input(Field::Search)
                .read(cx)
                .focus_handle(cx)
                .is_focused(win)
        );
        editor.update(cx, |e, cx| {
            e.set_text(Field::Search, "字体".into(), win, cx)
        });
        win.refresh();
        win.draw(cx).clear(cx);
        click(win, cx, 85., 155.);
        assert!(
            editor.read(cx).style_page == StylePage::Icons && editor.read(cx).page == Page::Style
        );
        assert_eq!(editor.read(cx).text(Field::Search, cx), "字体");
        picture(win, cx, &format!("{prefix}-search-font"));
        // Changing the right-hand tab should preserve both the search text and the hits.
        let left = 225. + layout::page_padding(win.viewport_size().width.into());
        click(win, cx, left + 12., 132.);
        assert!(editor.read(cx).style_page == StylePage::Box);
        assert_eq!(editor.read(cx).text(Field::Search, cx), "字体");
        for k in ["ctrl-f", "down", "down", "enter"] {
            key(win, cx, k);
        }
        assert!(editor.read(cx).style_page == StylePage::Title);
    })
    .unwrap();
    cx.background_executor()
        .timer(Duration::from_millis(180))
        .await;
    h.update(cx, |_, win, cx| {
        picture(win, cx, &format!("{prefix}-search-tab"));
        let e = editor.read(cx);
        let scroll = &e.scrolls[e.scroll_id()];
        println!(
            "search {prefix} offset={:?} max={:?}",
            scroll.offset(),
            scroll.max_offset()
        );
        assert!(scroll.offset().y < px(-110.));
        scroll.set_offset(point(px(0.), px(-55.)));
        win.refresh();
        win.draw(cx).clear(cx);
        let e = editor.read(cx);
        assert_eq!(e.scrolls[e.scroll_id()].offset().y, px(-55.));
        assert_eq!(e.text(Field::Search, cx), "字体");
        key(win, cx, "escape");
        assert!(editor.read(cx).text(Field::Search, cx).is_empty());
        editor.update(cx, |e, cx| {
            e.set_text(Field::Search, "没有匹配的词".into(), win, cx)
        });
        picture(win, cx, &format!("{prefix}-search-empty"));
        click(win, cx, 186., 69.);
        assert!(editor.read(cx).text(Field::Search, cx).is_empty());
        editor.update(cx, |e, cx| e.show(Page::Organize, win, cx));
        win.refresh();
        win.draw(cx).clear(cx);
        let before = editor.read(cx).draft.rules.entries.clone();
        let x = start_drag(win, cx, 1, 351.);
        assert!(cx.has_active_drag());
        assert_eq!(before, editor.read(cx).draft.rules.entries);
        picture(win, cx, &format!("{prefix}-rules-drag"));
        drag_pointer(win, cx, "up", x, 351.);
        let mut moved = before.clone();
        moved[1..=3].rotate_left(1);
        assert_eq!(moved, editor.read(cx).draft.rules.entries);
        picture(win, cx, &format!("{prefix}-rules-placed"));
        start_drag(win, cx, 3, 239.);
        drag_pointer(win, cx, "up", x, 239.);
        assert_eq!(before, editor.read(cx).draft.rules.entries);
        start_drag(win, cx, 1, 351.);
        key(win, cx, "escape");
        assert!(!cx.has_active_drag());
        drag_pointer(win, cx, "up", x, 351.);
        assert_eq!(before, editor.read(cx).draft.rules.entries);
        start_drag(win, cx, 1, 351.);
        drag_pointer(win, cx, "move", 90., 351.);
        drag_pointer(win, cx, "up", 90., 351.);
        assert_eq!(before, editor.read(cx).draft.rules.entries);
        start_drag(win, cx, before.len() - 1, 219.);
        assert!(!cx.has_active_drag());
        drag_pointer(win, cx, "up", x, 219.);
        assert_eq!(before, editor.read(cx).draft.rules.entries);
        editor.update(cx, |e, cx| {
            let list = &mut e.draft.rules.entries;
            for i in 1..=20 {
                let mut copy = list[1].clone();
                copy.name = format!("示例规则 {i:02}");
                list.insert(list.len() - 1, copy);
            }
            cx.notify();
        });
        win.refresh();
        win.draw(cx).clear(cx);
        start_drag(win, cx, 1, f32::from(win.viewport_size().height) - 6.);
        assert!(cx.has_active_drag());
    })
    .unwrap();
    cx.background_executor()
        .timer(Duration::from_millis(370))
        .await;
    h.update(cx, |_, win, cx| {
        picture(win, cx, &format!("{prefix}-rules-scroll"));
        let e = editor.read(cx);
        let offset = e.scrolls[e.scroll_id()].offset().y;
        println!("rule drag {prefix} offset={offset:?}");
        assert!(offset < px(-25.));
        key(win, cx, "escape");
        editor.update(cx, |e, cx| {
            e.draft.rules.entries = e.baseline.settings.rules.entries.clone();
            e.show(Page::General, win, cx);
        });
    })
    .unwrap();
}

// Only the standalone, hidden editor uses this path. No system input or live profiles.
async fn layout_check(
    h: AnyWindowHandle,
    editor: &Entity<Editor>,
    hwnd: HWND,
    theme: ThemeChoice,
    cx: &mut AsyncApp,
) {
    use std::time::Duration;
    if let Ok(origin) = std::env::var("POMDESK_TEST_ORIGIN") {
        let (x, y) = origin.split_once(',').expect("test origin is x,y");
        // This function only runs in a hidden snapshot build. Move that HWND
        // to a real monitor before measuring the new client and scale factor.
        unsafe {
            assert!(!IsWindowVisible(hwnd).as_bool());
            SetWindowPos(
                hwnd,
                None,
                x.parse().unwrap(),
                y.parse().unwrap(),
                0,
                0,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
            )
            .unwrap();
        }
        cx.background_executor()
            .timer(Duration::from_millis(350))
            .await;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    assert_ne!(dpi, 0);
    println!("LAYOUT dpi={dpi}");
    let pages = [
        (Page::General, "general"),
        (Page::Style, "appearance"),
        (Page::Interaction, "interaction"),
        (Page::Manage, "manage"),
        (Page::Organize, "rules"),
        (Page::Backups, "backups"),
        (Page::Extensions, "extensions"),
        (Page::About, "about"),
    ];
    for (prefix, width, height) in [("regular", 1080, 722), ("narrow", 800, 560)] {
        resize_hidden(hwnd, width, height);
        cx.background_executor()
            .timer(Duration::from_millis(220))
            .await;
        h.update(cx, |_, win, cx| {
            assert_eq!(unsafe { GetDpiForWindow(hwnd) }, dpi);
            assert!((win.scale_factor() - dpi as f32 / 96.).abs() < 0.01);
            let size = win.viewport_size();
            let mut client = RECT::default();
            let mut outer = RECT::default();
            unsafe {
                GetClientRect(hwnd, &mut client).unwrap();
                GetWindowRect(hwnd, &mut outer).unwrap();
            }
            println!(
                "{prefix} requested={width}x{height} actual={}x{} client={}x{} outer={}x{}",
                f32::from(size.width),
                f32::from(size.height),
                client.right,
                client.bottom,
                outer.right - outer.left,
                outer.bottom - outer.top
            );
            assert!((f32::from(size.width) - client.right as f32 * 96. / dpi as f32).abs() <= 1.);
            assert!((f32::from(size.height) - client.bottom as f32 * 96. / dpi as f32).abs() <= 1.);
            assert!(f32::from(size.width) >= width as f32 - 1.);
            assert!(f32::from(size.height) >= height as f32 - 1.);
            editor.update(cx, |e, cx| {
                assert!(!e.hosted);
                e.dark = apply_theme(theme, win.appearance(), cx);
                e.scope = None;
                e.boxes.truncate(4);
                e.draft.storage_root.clear();
                e.cli_path = CliPath::On;
            });
            for (page, name) in pages {
                editor.update(cx, |e, cx| e.show(page, win, cx));
                picture(win, cx, &format!("{prefix}-{name}"));
            }
            editor.update(cx, |e, cx| {
                e.show(Page::General, win, cx);
                e.draft.storage_root = format!(
                    r"D:\{}\归档\PomDeskFiles",
                    "VeryLongDemoDirectory".repeat(4)
                );
            });
            picture(win, cx, &format!("{prefix}-path"));
        })
        .unwrap();
        interaction_check(h, editor, prefix, cx).await;
        management_check(h, editor, prefix, cx).await;
        h.update(cx, |_, win, cx| {
            editor.update(cx, |e, cx| e.select_scope(Some(1), win, cx));
            editor.update(cx, |e, cx| {
                e.draft.storage_root.clear();
                e.draft.boxes.entry(1).or_default().radius = Some(9);
                e.changed(cx);
                e.reset(win, cx);
                assert!(e.show_undo);
            });
            picture(win, cx, &format!("{prefix}-undo"));
            editor.update(cx, |e, cx| {
                e.show(Page::Manage, win, cx);
                for i in 5..=12 {
                    e.boxes.push((i, format!("样例盒子 {i}")));
                }
            });
            win.refresh();
            win.draw(cx).clear(cx);
            let position = point(px(235.), px(260.));
            win.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    ..Default::default()
                }),
                cx,
            );
            win.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-155.))),
                    ..Default::default()
                }),
                cx,
            );
            win.draw(cx).clear(cx);
        })
        .unwrap();
        for (state, delay, x) in [
            (
                "scroll",
                400,
                h.update(cx, |_, win, _| f32::from(win.viewport_size().width))
                    .unwrap()
                    - 7.,
            ),
            ("hover", 400, 235.),
            ("idle", 700, 235.),
        ] {
            if state == "idle" {
                // Hidden windows can miss compositor frames. Draw after the
                // 2 s hold so the thumb has a frame to start its 500 ms fade.
                cx.background_executor()
                    .timer(Duration::from_millis(2100))
                    .await;
                h.update(cx, |_, win, cx| win.draw(cx).clear(cx)).unwrap();
            }
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            h.update(cx, |_, win, cx| {
                assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool());
                picture(win, cx, &format!("{prefix}-manage-{state}"));
                win.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: point(px(x), px(260.)),
                        ..Default::default()
                    }),
                    cx,
                );
                win.draw(cx).clear(cx);
            })
            .unwrap();
        }
    }
    h.update(cx, |_, win, _| win.remove_window()).unwrap();
}

async fn drag_trial(h: AnyWindowHandle, editor: &Entity<Editor>, cx: &mut AsyncApp) {
    h.update(cx, |_, win, cx| {
        editor.update(cx, |e, cx| e.select_scope(None, win, cx));
        picture(win, cx, "before");
        win.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position: point(px(812.), px(291.)),
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        for x in [826., 860., 895.] {
            win.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(px(x), px(291.)),
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }),
                cx,
            );
        }
    })
    .unwrap();
    // GPUI delivers subscriptions after the current window update completes.
    cx.background_executor()
        .timer(std::time::Duration::from_millis(150))
        .await;
    h.update(cx, |_, win, cx| {
        picture(win, cx, "during");
        assert!(editor.read(cx).previewing_only());
        win.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                position: point(px(895.), px(291.)),
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
    })
    .unwrap();
    h.update(cx, |_, _, cx| {
        assert!(!editor.update(cx, |e, cx| e.may_close(cx)));
    })
    .unwrap();
}

// Exercise the real desktop/editor pipe with the same code paths as a
// control callback. The parent process supplies only synthetic lab profiles.
fn hosted_trial(editor: &Entity<Editor>, win: &mut Window, cx: &mut App) {
    let action = std::env::var("POMDESK_TEST_ACTION").unwrap();
    let close = editor.update(cx, |e, cx| {
        let id = e.boxes[0].0;
        e.select_scope(Some(id), win, cx);
        match action.as_str() {
            "preview" | "crash" | "failure" => {
                e.adjust(Adjust::Size, 64, cx);
                if action == "failure" {
                    e.release_slider(cx);
                }
            }
            "save" => {
                e.draft.boxes.entry(id).or_default().blur = Some(false);
                e.changed(cx);
                for size in [52, 56, 60, 64] {
                    e.adjust(Adjust::Size, size, cx);
                }
                e.release_slider(cx);
                e.draft.boxes.entry(id).or_default().labels = Some(false);
                e.changed(cx);
                e.draft.boxes.entry(id).or_default().border = Some(false);
                e.changed(cx);
            }
            "manage" => {
                let style = e.draft.style(id);
                assert_eq!(style.icon_size, 64);
                assert!(!style.blur && !style.border && !style.labels);
                e.show(Page::Organize, win, cx);
                e.select_rule(0, win, cx);
                e.set_text(Field::RuleName, "尚未确认".into(), win, cx);
                // Wait for the host command queued by --collect-desktop.
                assert!(!e.saving);
                return false;
            }
            "rules" | "confirm" => {
                e.show(Page::Organize, win, cx);
                e.select_rule(0, win, cx);
                e.set_text(Field::RuleName, "试验规则".into(), win, cx);
                e.stash(cx);
                if action == "confirm" {
                    assert!(e.validate_rules(win, cx));
                }
                e.draft.show_hidden = true;
                e.changed(cx);
            }
            "days" | "invalid-days" => {
                e.show(Page::Backups, win, cx);
                assert!(e.saving);
                return false;
            }
            "invalid-rule" => {
                e.show(Page::Organize, win, cx);
                e.add_rule(win, cx);
                e.set_text(Field::Target, "   ".into(), win, cx);
                assert!(!e.validate_rules(win, cx));
                assert!(e.selected.is_some() && e.failure);
            }
            "fast-undo" => {
                e.draft.show_hidden = true;
                e.changed(cx);
                e.draft.snap = false;
                e.changed(cx);
                e.undo_settings(win, cx);
                assert!(e.draft.show_hidden && e.draft.snap);
            }
            "rename" => {
                e.show(Page::Manage, win, cx);
                e.dialog = Some(Dialog::Rename(id));
                e.set_text(Field::Rename, "尚未确认".into(), win, cx);
            }
            "undo" => {
                e.draft.snap = false;
                e.changed(cx);
                e.undo_settings(win, cx);
            }
            "cycle" => {}
            other => panic!("unknown trial {other}"),
        }
        let close = e.may_close(cx);
        assert_eq!(
            close,
            matches!(
                action.as_str(),
                "cycle" | "rename" | "preview" | "crash" | "invalid-rule"
            )
        );
        close
    });
    if action == "crash" {
        std::process::exit(3);
    }
    if close {
        win.remove_window();
    }
}

pub(super) fn check_reply(editor: &Entity<Editor>, win: &mut Window, cx: &mut App) {
    let e = editor.read(cx);
    match std::env::var("POMDESK_TEST_ACTION").as_deref() {
        Ok("manage") if !e.saving => {
            assert_eq!(e.collection.as_ref().unwrap().selected().len(), 2);
            assert!(e.selected.is_some());
            assert_eq!(e.text(Field::RuleName, cx), "尚未确认");
            picture(win, cx, "preview");
            win.remove_window();
        }
        Ok(action @ ("days" | "invalid-days")) if e.backups.is_some() => {
            let valid = action == "days";
            let close = editor.update(cx, |e, cx| {
                // Retain focus to exercise the actual close callback's validation.
                e.backups = None;
                e.input(Field::Days)
                    .update(cx, |input, cx| input.focus(win, cx));
                e.set_text(Field::Days, if valid { "21" } else { "0" }.into(), win, cx);
                let close = e.may_close(cx);
                assert_eq!(close, !valid);
                if !valid {
                    assert!(e.failure && e.draft == e.baseline.settings);
                }
                close
            });
            if close {
                win.remove_window();
            }
        }
        Ok("failure") if e.failure => {
            assert!(!e.saving && e.draft == e.baseline.settings);
            assert_eq!(
                e.draft.style(e.boxes[0].0).icon_size,
                preferences::Style::default().icon_size
            );
            assert!(e.message.contains("已恢复"));
            picture(win, cx, "failure");
            assert!(editor.update(cx, |e, cx| e.may_close(cx)));
            win.remove_window();
        }
        _ => {}
    }
}

pub async fn run(h: AnyWindowHandle, editor: &Entity<Editor>, cx: &mut AsyncApp) {
    let (hwnd, hosted) = h
        .update(cx, |_, w, cx| {
            let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(w).unwrap().as_raw()
            else {
                panic!()
            };
            (HWND(raw.hwnd.get() as _), editor.read(cx).hosted)
        })
        .unwrap();
    if !hosted && let Ok(mode) = std::env::var("POMDESK_LAYOUT_CHECK") {
        let theme = if mode == "light" {
            ThemeChoice::Light
        } else {
            ThemeChoice::Dark
        };
        layout_check(h, editor, hwnd, theme, cx).await;
        return;
    }
    resize_hidden(hwnd, 1080, 722);
    cx.background_executor()
        .timer(std::time::Duration::from_millis(180))
        .await;
    if hosted {
        if std::env::var("POMDESK_TEST_ACTION").as_deref() == Ok("drag") {
            drag_trial(h, editor, cx).await;
        } else {
            h.update(cx, |_, win, cx| hosted_trial(editor, win, cx))
                .unwrap();
        }
        return;
    }
    h.update(cx, |_, win, cx| {
        let id = editor.read(cx).boxes.first().map(|b| b.0);
        editor.update(cx, |e, cx| {
            e.draft.defaults.opacity = 20;
            e.dark = apply_theme(ThemeChoice::Light, win.appearance(), cx);
            e.select_scope(None, win, cx);
        });
        picture(win, cx, "global");
        click(win, cx, 941., 82.);
        win.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: point(px(902.), px(175.)),
                ..Default::default()
            }),
            cx,
        );
        picture(win, cx, "menu");
        assert!(editor.read(cx).menu.is_some());
        if let Some(id) = id {
            click(win, cx, 902., 175.);
            assert_eq!(editor.read(cx).scope, Some(id));
            click(win, cx, 988., 238.);
            editor.update(cx, |e, cx| {
                assert_eq!(e.draft.boxes[&id].blur, Some(!e.draft.defaults.blur));
                e.adjust(Adjust::Size, 64, cx);
                e.release_slider(cx);
                e.sync_sliders(win, cx);
            });
            picture(win, cx, "box");
            click(win, cx, 988., 385.);
            assert_eq!(editor.read(cx).draft.boxes[&id].border, Some(false));
            editor.update(cx, |e, cx| e.select_scope(None, win, cx));
            win.draw(cx).clear(cx);
            click(win, cx, 383., 130.);
            click(win, cx, 988., 287.);
            assert!(!editor.read(cx).draft.defaults.labels);
            {
                picture(win, cx, "icons");
                assert!(editor.read(cx).style_page == StylePage::Icons);
                click(win, cx, 488., 130.);
                picture(win, cx, "title");
                assert!(editor.read(cx).style_page == StylePage::Title);
                click(win, cx, 318., 130.);
                assert!(editor.read(cx).style_page == StylePage::Box);
            }
        }
        for (page, file) in [
            (Page::General, "general"),
            (Page::Interaction, "interaction"),
            (Page::Manage, "manage"),
            (Page::Organize, "rules"),
            (Page::Extensions, "extensions"),
            (Page::About, "about"),
        ] {
            editor.update(cx, |e, cx| e.show(page, win, cx));
            picture(win, cx, file);
        }
        {
            editor.update(cx, |e, cx| {
                e.show(Page::Organize, win, cx);
                e.select_rule(2, win, cx);
                e.set_text(Field::Sample, "报告.pdf".into(), win, cx);
            });
            picture(win, cx, "rule");
            editor.update(cx, |e, cx| {
                e.show(Page::Backups, win, cx);
                e.receive(
                    CommandToEditor::Backups(vec![BackupInfo {
                        id: "sample".into(),
                        date: "2026-12-15 09:00".into(),
                        displays: "2 屏".into(),
                        manual: true,
                        boxes: vec![[0, 0, 300, 230], [350, 0, 320, 270], [0, 275, 560, 350]],
                        added: vec!["文档".into()],
                        removed: vec![],
                        moved: vec!["图片".into()],
                    }]),
                    win,
                    cx,
                );
            });
            picture(win, cx, "backups");
            editor.update(cx, |e, cx| {
                e.dialog = Some(Dialog::Restore(e.backups.as_ref().unwrap()[0].clone()));
                cx.notify();
            });
            picture(win, cx, "restore");
            editor.update(cx, |e, cx| {
                e.show(Page::Manage, win, cx);
                e.receive(
                    CommandToEditor::Collection(
                        vec![MoveItem {
                            source: "样例目录\\报告.pdf".into(),
                            destination: "收纳示例\\文档\\报告.pdf".into(),
                            category: "文档".into(),
                        }],
                        2,
                    ),
                    win,
                    cx,
                );
            });
            picture(win, cx, "collect");
            click(win, cx, 355., 224.);
            picture(win, cx, "expanded");
            click(win, cx, 988., 280.);
            editor.update(cx, |e, cx| {
                let collection = e.collection.as_ref().unwrap();
                assert!(collection.selected().is_empty());
                e.saving=true;
                e.receive(CommandToEditor::Done,win,cx);
                assert!(!e.saving && e.collection.is_some());
                let mut report = String::from(
                    "失败  ·  样例目录\\占用.txt\n文件正由其他进程使用，已保留原件。",
                );
                for i in 1..=12 {
                    report.push_str(&format!(
                        "\n样例 {i}  ·  已移动\n  D:\\测试桌面\\文档 {i}.pdf → D:\\收纳示例\\文档\\文档 {i}.pdf"
                    ));
                }
                e.receive(CommandToEditor::Report(report),win,cx);
                assert!(e.collection.is_none());
            });
            picture(win,cx,"report");
            let position=point(px(400.),px(300.));
            win.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {position,..Default::default()}),cx);
            win.dispatch_event(PlatformInput::Scroll(ScrollEvent{
                position,delta:ScrollDelta::Pixels(point(px(0.),px(-1000.))),..Default::default()
            }),cx);
            picture(win,cx,"report-end");
            editor.update(cx,|e,cx|{
                e.dialog=None;
                let mut boxes = e.boxes.clone();
                boxes.push((991, "新建样例".into()));
                let mut settings=e.baseline.settings.clone();
                settings.login_startup=true;
                settings.storage_root="D:\\收纳示例".into();
                let refresh = Opening {
                    default_storage: e.default_storage.clone(),
                    default_backup: e.default_backup.clone(),
                    revision: e.baseline.revision + 1,
                    startup_legacy: true,
                    cli_path: CliPath::On,
                    settings,
                    boxes,
                    scope: e.scope,
                    system: None,
                    targets: vec!["样例".into()],
                    mappings: e.mappings.clone(),
                    box_info: e.box_info.clone(),
                };
                e.receive(CommandToEditor::Refresh(Box::new(refresh)), win, cx);
                assert_eq!(e.targets, ["样例"]);
                assert_eq!(e.draft.style(id.unwrap()).icon_size, 64);
                assert!(e.startup_legacy && e.draft.login_startup);
                assert_eq!(e.cli_path, CliPath::On);
                assert_eq!(e.draft.storage_root,"D:\\收纳示例");
                e.show(Page::General,win,cx);
            });
            picture(win,cx,"startup");
            editor.update(cx,|e,cx|{
                e.show(Page::Style, win, cx);
                e.reset(win, cx);
                e.select_scope(None, win, cx);
                e.dark = apply_theme(ThemeChoice::Dark, win.appearance(), cx);
            });
            picture(win, cx, "dark");
            editor.update(cx, |e, cx| {
                e.set_text(Field::Search, "字体".into(), win, cx);
            });
            picture(win, cx, "search");
            click(win, cx, 85., 150.);
            assert!(editor.read(cx).style_page == StylePage::Icons);
        }
    })
    .unwrap();
    h.update(cx, |_, win, _| win.remove_window()).unwrap();
}
