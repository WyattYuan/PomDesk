//! Exercise the shipped GPUI executable, without the snapshot feature or an
//! interactive desktop switch. The parent owns the desktop until child exit.
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{Owned, BOOL, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::{
            ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR,
            MONITORINFO, MONITOR_DEFAULTTONULL,
        },
        System::{StationsAndDesktops::*, Threading::*},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};

#[derive(Default)]
struct WindowProbe {
    pid: u32,
    visible: Vec<(HWND, RECT)>,
    visited: bool,
}

unsafe extern "system" fn find_windows(hwnd: HWND, data: LPARAM) -> BOOL {
    let state = &mut *(data.0 as *mut WindowProbe);
    state.visited = true;
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == state.pid && IsWindowVisible(hwnd).as_bool() {
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_ok() {
            state.visible.push((hwnd, rect));
        }
    }
    BOOL(1)
}

struct Child(Owned<HANDLE>);

impl Drop for Child {
    fn drop(&mut self) {
        // This is the exact process handle returned by CreateProcessW for the
        // isolated --lab editor, never a handle found by name.
        unsafe {
            if WaitForSingleObject(*self.0, 0) == WAIT_TIMEOUT {
                let _ = TerminateProcess(*self.0, 1);
                let _ = WaitForSingleObject(*self.0, 5000);
            }
        }
    }
}

struct PrivateDesktop(HDESK);
impl PrivateDesktop {
    fn windows(&self, pid: u32) -> Vec<(HWND, RECT)> {
        let mut state = WindowProbe {
            pid,
            ..Default::default()
        };
        // SAFETY: EnumDesktopWindows calls find_windows synchronously. A fresh
        // desktop can return FALSE without a last error before its first window.
        unsafe {
            SetLastError(ERROR_SUCCESS);
            if let Err(error) = EnumDesktopWindows(
                Some(self.0),
                Some(find_windows),
                LPARAM((&mut state as *mut WindowProbe) as isize),
            ) {
                assert!(
                    !state.visited && error.code() == S_OK,
                    "could not enumerate test desktop: {error}"
                );
            }
        }
        state.visible
    }
}
impl Drop for PrivateDesktop {
    fn drop(&mut self) {
        unsafe {
            CloseDesktop(self.0).expect("release test desktop");
        }
    }
}

#[test]
#[ignore = "needs a built package in POMDESK_PACKAGE_DIR"]
fn shipped_settings_editor_opens_and_closes() {
    with_editor(|_| {});
}

struct Editor<'a> {
    desktop: &'a PrivateDesktop,
    pid: u32,
    main: HWND,
}

#[derive(Debug, Clone, Copy)]
enum Dismiss {
    Escape,
    Outside,
    KeyboardRename,
    MouseRename,
    LastRow,
}

impl Editor<'_> {
    fn visible(&self) -> Vec<(HWND, RECT)> {
        let windows = self.desktop.windows(self.pid);
        assert!(
            windows.iter().any(|w| w.0 == self.main),
            "lost the main editor window"
        );
        windows
    }

    fn post(&self, hwnd: HWND, message: u32, w: usize, l: isize) {
        assert!(self.visible().iter().any(|entry| entry.0 == hwnd));
        // SAFETY: target belongs to this private --lab child and parameters
        // carry only message values (no pointers or global input).
        unsafe { PostMessageW(Some(hwnd), message, WPARAM(w), LPARAM(l)).unwrap() }
    }

    fn click(&self, x: i32, y: i32) {
        self.click_at(self.main, x, y);
    }

    fn click_at(&self, hwnd: HWND, x: i32, y: i32) {
        let position = ((y as isize) << 16) | x as isize;
        self.post(hwnd, WM_MOUSEMOVE, 0, position);
        self.post(hwnd, WM_LBUTTONDOWN, 1, position);
        self.post(hwnd, WM_LBUTTONUP, 0, position);
    }

    fn key(&self, vk: usize, scan: isize) {
        let lparam = (scan << 16) | 1;
        self.post(self.main, WM_KEYDOWN, vk, lparam);
        self.post(self.main, WM_KEYUP, vk, lparam | 0xc000_0000u32 as isize);
    }

    fn check_menu(&self, label: &str, x: i32, y: i32, scale: f32, height: f32, action: Dismiss) {
        let before = self.visible();
        self.click(x, y);
        let start = Instant::now();
        let popup = loop {
            let visible = self.visible();
            if let Some((hwnd, _)) = visible
                .iter()
                .find(|w| !before.iter().any(|old| old.0 == w.0))
            {
                break *hwnd;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "{label}: no new window after click at ({x},{y}), visible={visible:?}"
            );
            thread::sleep(Duration::from_millis(30));
        };
        let opened = start.elapsed();
        // Reject a transient HWND that GPUI immediately replaces with an inline menu.
        thread::sleep(Duration::from_millis(350));
        let (_, r) = self
            .visible()
            .into_iter()
            .find(|w| w.0 == popup)
            .unwrap_or_else(|| panic!("{label}: popup disappeared before input"));
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut anchor = POINT { x, y };
        // SAFETY: both out parameters refer to live stack values.
        unsafe {
            assert!(ClientToScreen(self.main, &mut anchor).as_bool());
            assert!(GetMonitorInfoW(
                MonitorFromWindow(self.main, MONITOR_DEFAULTTONULL),
                &mut monitor
            )
            .as_bool());
        }
        assert_eq!(unsafe { GetWindow(popup, GW_OWNER) }.unwrap(), self.main);
        let popup_dpi = unsafe { GetDpiForWindow(popup) };
        assert_eq!(popup_dpi, unsafe { GetDpiForWindow(self.main) });
        let area = monitor.rcWork;
        println!(
            "{label} dpi={popup_dpi} open_ms={ms}: popup={popup:?} bounds={r:?} work={area:?} anchor={anchor:?}",
            ms = opened.as_millis()
        );
        assert!(
            r.left >= area.left
                && r.right <= area.right
                && r.top >= area.top
                && r.bottom <= area.bottom
        );
        assert!(r.left <= anchor.x && anchor.x <= r.right);
        // Compare the client, not the invisible resize border. All Win32
        // coordinates here are physical, including negative monitor origins.
        let mut client = RECT::default();
        let mut origin = POINT::default();
        unsafe {
            GetClientRect(popup, &mut client).unwrap();
            assert!(ClientToScreen(popup, &mut origin).as_bool());
        }
        let px = |dip: f32| (dip * scale).round() as i32;
        println!("client={client:?} origin={origin:?}");
        assert!((client.right - px(202.)).abs() <= 1);
        assert!((client.bottom - px(height)).abs() <= 1);
        let expected_x = (anchor.x + px(18.) - client.right)
            .clamp(area.left + px(8.), area.right - px(8.) - client.right);
        let down = anchor.y + px(15.);
        let expected_y = if down + client.bottom + px(8.) > area.bottom {
            anchor.y - px(15.) - client.bottom
        } else {
            down
        };
        assert!((origin.x - expected_x).abs() <= 1);
        assert!((origin.y - expected_y).abs() <= 1);
        if matches!(action, Dismiss::LastRow) {
            assert!(
                origin.y + client.bottom < anchor.y,
                "expected an upward menu"
            );
        }
        let start = Instant::now();
        match action {
            Dismiss::Escape => self.key(0x1b, 1),
            Dismiss::Outside => self.click((320. * scale) as i32, (84. * scale) as i32),
            Dismiss::KeyboardRename => {
                self.key(0x28, 0x150); // Down selects the first entry.
                self.key(0x0d, 0x1c); // Enter opens rename.
            }
            // A standalone --lab editor never sends management commands to the host.
            // Click the far end of the last row to detect clipping of the hit area.
            Dismiss::LastRow => self.click_at(popup, px(178.), px(height - 24.)),
            Dismiss::MouseRename => {
                let mut activation = 0;
                // A mouse click should reach the popup without deactivating the editor.
                let sent = unsafe {
                    SendMessageTimeoutW(
                        popup,
                        WM_MOUSEACTIVATE,
                        WPARAM(self.main.0 as usize),
                        LPARAM(((WM_LBUTTONDOWN as isize) << 16) | HTCLIENT as isize),
                        SMTO_ABORTIFHUNG,
                        1500,
                        Some(&mut activation),
                    )
                };
                assert_ne!(sent.0, 0);
                assert_eq!(activation, MA_NOACTIVATE as usize);
                self.click_at(popup, (60. * scale) as i32, (24. * scale) as i32);
            }
        }
        while self.visible().iter().any(|w| w.0 == popup) {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "{label}: {action:?} did not dismiss popup"
            );
            thread::sleep(Duration::from_millis(30));
        }
        let responsive = unsafe {
            SendMessageTimeoutW(
                self.main,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                1500,
                None,
            )
            .0
        };
        assert_ne!(responsive, 0, "owner stalled after {action:?}");
        println!(
            "{action:?} close_and_reply_ms={}",
            start.elapsed().as_millis()
        );
        if matches!(action, Dismiss::KeyboardRename | Dismiss::MouseRename) {
            // If the command failed to open the local dialog, Esc would close
            // the editor and the subsequent menu or visibility check would fail.
            thread::sleep(Duration::from_millis(175));
            self.key(0x1b, 1);
        }
        thread::sleep(Duration::from_millis(100));
        self.visible();
    }
}

#[test]
#[ignore = "needs a built package in POMDESK_PACKAGE_DIR"]
fn shipped_box_menus_open_and_escape_independently() {
    with_box_page(|editor| {
        let (scale, right) = editor.menu_origin();
        let px = |dip: f32| (dip * scale).round() as i32;
        let more =
            |action| editor.check_menu("更多", px(right - 16.), px(190.), scale, 198., action);
        let create =
            |action| editor.check_menu("新建", px(right - 45.), px(132.), scale, 119., action);
        more(Dismiss::Escape);
        create(Dismiss::Escape);
        more(Dismiss::KeyboardRename);
        more(Dismiss::MouseRename);
        create(Dismiss::Outside);
        more(Dismiss::Escape);
    });
}

#[test]
#[ignore = "needs POMDESK_PACKAGE_DIR and two monitors with different DPI"]
fn shipped_box_menus_follow_monitor_dpi() {
    with_box_page(|editor| editor.check_other_displays());
}

fn with_box_page(exercise: impl FnOnce(&Editor<'_>)) {
    // Keep physical coordinates local to this test thread.
    struct RestoreDpi(DPI_AWARENESS_CONTEXT);
    impl Drop for RestoreDpi {
        fn drop(&mut self) {
            unsafe {
                SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    assert!(!previous.0.is_null());
    let _restore = RestoreDpi(previous);
    with_editor(|editor| {
        let scale = unsafe { GetDpiForWindow(editor.main) } as f32 / 96.;
        assert!(scale > 0.);
        let px = |dip: f32| (dip * scale).round() as i32;
        editor.click(px(96.), px(299.)); // 盒子管理
        thread::sleep(Duration::from_millis(350));
        exercise(editor);
    });
}

unsafe extern "system" fn collect_monitor(
    handle: HMONITOR,
    _: HDC,
    _: *mut RECT,
    p: LPARAM,
) -> BOOL {
    // EnumDisplayMonitors is synchronous and receives the address of the local Vec.
    (*(p.0 as *mut Vec<HMONITOR>)).push(handle);
    BOOL(1)
}

impl Editor<'_> {
    fn menu_origin(&self) -> (f32, f32) {
        let mut client = RECT::default();
        let dpi = unsafe {
            GetClientRect(self.main, &mut client).unwrap();
            GetDpiForWindow(self.main)
        };
        assert_ne!(dpi, 0);
        let scale = dpi as f32 / 96.;
        let width = client.right as f32 / scale;
        let inset = ((width - 800.) * 0.17 + 26.).clamp(26., 100.);
        let right = width - inset;
        println!("client={client:?} dpi={dpi}");
        (scale, right)
    }

    fn check_other_displays(&self) {
        let mut monitors = Vec::<HMONITOR>::new();
        let original = unsafe {
            EnumDisplayMonitors(
                None,
                None,
                Some(collect_monitor),
                LPARAM((&mut monitors as *mut Vec<_>) as isize),
            )
            .ok()
            .unwrap();
            MonitorFromWindow(self.main, MONITOR_DEFAULTTONULL)
        };
        if monitors.len() < 2 {
            println!("single monitor, cross-display case not exercised");
            return;
        }
        for monitor in monitors
            .into_iter()
            .filter(|m| *m != original)
            .chain([original])
        {
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let (mut dpi, mut y_dpi) = (0, 0);
            unsafe {
                assert!(GetMonitorInfoW(monitor, &mut info).as_bool());
                GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y_dpi).unwrap();
            }
            let area = info.rcWork;
            let size = |d: i32| (d * dpi as i32 + 48) / 96;
            if area.right - area.left < size(836) || area.bottom - area.top < size(608) {
                println!("work area too small for narrow window {area:?}");
                continue;
            }
            // A cross-DPI move can apply a Windows suggested rect. Size again
            // after the DPI notification, always on the same private child.
            // Move near the target origin first. The old screen's minimum
            // window size can keep a bottom-aligned move on the wrong screen.
            for (x, y) in [
                (area.left + 8, area.top + 8),
                (area.right - size(836), area.bottom - size(608)),
            ] {
                self.visible();
                unsafe {
                    SetWindowPos(
                        self.main,
                        None,
                        x,
                        y,
                        size(824),
                        size(596),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                    .unwrap();
                }
                thread::sleep(Duration::from_millis(260));
                let (_, rect) = self
                    .visible()
                    .into_iter()
                    .find(|(h, _)| *h == self.main)
                    .unwrap();
                println!(
                    "target={area:?} expected_dpi={dpi} actual={rect:?} dpi={}",
                    unsafe { GetDpiForWindow(self.main) }
                );
            }
            assert_eq!(
                unsafe { MonitorFromWindow(self.main, MONITOR_DEFAULTTONULL) },
                monitor
            );
            let (scale, right) = self.menu_origin();
            assert_eq!(unsafe { GetDpiForWindow(self.main) }, dpi);
            let px = |dip: f32| (dip * scale).round() as i32;
            self.check_menu(
                "新建",
                px(right - 45.),
                px(132.),
                scale,
                119.,
                Dismiss::Escape,
            );
            self.check_menu(
                "更多",
                px(right - 16.),
                px(190.),
                scale,
                198.,
                Dismiss::MouseRename,
            );
            // Last mapped folder: deliberately force an upward opening.
            self.check_menu(
                "末行更多",
                px(right - 16.),
                px(394.),
                scale,
                198.,
                Dismiss::LastRow,
            );
        }
    }
}

fn with_editor(exercise: impl FnOnce(&Editor<'_>)) {
    let dir =
        PathBuf::from(std::env::var_os("POMDESK_PACKAGE_DIR").expect("path to extracted package"))
            .canonicalize()
            .unwrap();
    let exe = dir.join("pomdesk-settings.exe");
    assert!(exe.is_file() && dir.join("PomDesk.exe").is_file());
    assert!(std::env::var_os("POMDESK_OFFSCREEN").is_none());
    let name = format!(
        "PomDesk-Package-{}-{:?}",
        std::process::id(),
        thread::current().id()
    );
    let mut desktop_name: Vec<_> = name.encode_utf16().chain([0]).collect();
    let mut cmd: Vec<_> = "pomdesk-settings.exe --lab"
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: both writable UTF-16 buffers outlive the process creation call.
    unsafe {
        let desktop = PrivateDesktop(
            CreateDesktopW(
                PCWSTR(desktop_name.as_ptr()),
                PCWSTR::null(),
                None,
                DESKTOP_CONTROL_FLAGS::default(),
                DESKTOP_CREATEWINDOW.0
                    | DESKTOP_CREATEMENU.0
                    | DESKTOP_READOBJECTS.0
                    | DESKTOP_WRITEOBJECTS.0
                    | DESKTOP_ENUMERATE.0,
                None,
            )
            .unwrap(),
        );
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop_name.as_mut_ptr()),
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        let start = Instant::now();
        CreateProcessW(
            &HSTRING::from(exe.as_os_str()),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS::default(),
            None,
            &HSTRING::from(dir.as_os_str()),
            &startup,
            &mut info,
        )
        .unwrap();
        let process = Child(Owned::new(info.hProcess));
        let _thread = Owned::new(info.hThread);
        let pid = info.dwProcessId;
        let (main, rect) = loop {
            thread::sleep(Duration::from_millis(30));
            let mut code = 0;
            GetExitCodeProcess(*process.0, &mut code).unwrap();
            assert_eq!(
                code, STILL_ACTIVE.0 as u32,
                "editor exited before displaying its window"
            );
            if let Some(editor) = desktop
                .windows(pid)
                .into_iter()
                .find(|(_, r)| r.right - r.left >= 700 && r.bottom - r.top >= 480)
            {
                break editor;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "private desktop did not receive the editor"
            );
        };
        let ready = start.elapsed();
        println!(
            "pid={} size={}x{} detected_ms={}",
            pid,
            rect.right - rect.left,
            rect.bottom - rect.top,
            ready.as_millis()
        );
        // Give the first frame and asynchronous asset loads time to finish.
        thread::sleep(Duration::from_millis(600));
        let editor = Editor {
            desktop: &desktop,
            pid,
            main,
        };
        exercise(&editor);
        editor.visible();
        assert_ne!(
            SendMessageTimeoutW(
                main,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                4000,
                None
            )
            .0,
            0
        );
        editor.post(main, WM_CLOSE, 0, 0);
        assert_eq!(WaitForSingleObject(*process.0, 10000), WAIT_OBJECT_0);
        let mut code = 0;
        GetExitCodeProcess(*process.0, &mut code).unwrap();
        assert_eq!(code, 0);
        println!(
            "closed normally, elapsed_ms={}",
            start.elapsed().as_millis()
        );
    }
}
