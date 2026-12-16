use super::*;
use windows::Win32::{
    System::Variant::VT_I4,
    UI::Accessibility::{AccessibleObjectFromWindow, IAccessible},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Desktop {
    root: HWND,
    view: HWND,
    list: HWND,
}

const HIDDEN_BY_POMDESK: PCWSTR = w!("PomDesk.HiddenDesktop.1");

// A property lives only as long as this particular Shell window. If the process
// was forcibly stopped, a subsequent launch can still undo its own hide.
pub(super) unsafe fn recover(root: HWND) {
    if let Some(desktop) = Desktop::find(root) {
        desktop.restore();
    }
}

impl Desktop {
    unsafe fn restore(self) {
        if GetPropW(self.list, HIDDEN_BY_POMDESK).0 == self.view.0 {
            if !visible(self.list) {
                let _ = ShowWindow(self.list, SW_SHOWNA);
            }
            if visible(self.list) {
                let _ = RemovePropW(self.list, HIDDEN_BY_POMDESK);
            }
        }
    }

    unsafe fn find(root: HWND) -> Option<Self> {
        let view = FindWindowExW(Some(root), None, w!("SHELLDLL_DefView"), None).ok()?;
        let list = FindWindowExW(Some(view), None, w!("SysListView32"), None).ok()?;
        Some(Self { root, view, list })
    }

    unsafe fn blank(self, target: HWND, point: POINT) -> bool {
        if !visible(self.list) {
            // With the raised desktop on Windows 11 the transparent DefView
            // can expose the wallpaper sibling after its list disappears.
            return target == self.view
                || target == self.root
                || FindWindowExW(Some(self.root), None, w!("WorkerW"), None).ok() == Some(target);
        }
        if target != self.list {
            return false;
        }
        // A covered list also answers accHitTest. Only ask the actual window
        // under the pointer. An icon, label, unknown or failed hit never counts.
        let mut raw = std::ptr::null_mut();
        if AccessibleObjectFromWindow(
            self.list,
            OBJID_CLIENT.0 as u32,
            &IAccessible::IID,
            &mut raw,
        )
        .is_err()
            || raw.is_null()
        {
            return false;
        }
        let client = IAccessible::from_raw(raw);
        client.accHitTest(point.x, point.y).is_ok_and(|hit| {
            hit.vt() == VT_I4 && i32::try_from(&hit).ok() == Some(CHILDID_SELF as i32)
        })
    }
}

unsafe fn visible(hwnd: HWND) -> bool {
    GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_VISIBLE.0 as isize != 0
}

// Keep this transient. Never write Explorer's icon preference or restore a
// replacement Shell window after Explorer restarts.
pub(super) struct Hidden(Option<Desktop>);

impl Drop for Hidden {
    fn drop(&mut self) {
        if let Some(desktop) = self.0 {
            unsafe {
                if Desktop::find(desktop.root) == Some(desktop) {
                    desktop.restore();
                }
            }
        }
    }
}

impl Desk {
    pub(super) unsafe fn listen_desktop(&mut self, enabled: bool) {
        self.gesture = Default::default();
        if !enabled {
            self.reveal_desktop();
        }
        if !self.lab && gesture::register(self.hub, enabled).is_err() && enabled {
            self.report("无法启用双击桌面，请重新开启此选项。");
        }
    }

    pub(super) unsafe fn desktop_input(&mut self, msg: &MSG) -> Result<()> {
        let root = self.root;
        let mut hit = None;
        if self.gesture.input(msg, |point| {
            let Some(root) = root else { return false };
            let target = WindowFromPoint(point);
            if GetAncestor(target, GA_ROOT) != root {
                return false;
            }
            hit = Desktop::find(root);
            hit.is_some_and(|desktop| desktop.blank(target, point))
        }) {
            if let Some(desktop) = hit {
                self.toggle_desktop(desktop)?;
            }
        }
        Ok(())
    }

    unsafe fn toggle_desktop(&mut self, desktop: Desktop) -> Result<()> {
        if self.quiet.is_some() {
            self.reveal_desktop();
            return self.paint(None);
        }
        if self.drag.is_some() || self.panels.values().any(|p| p.files().manipulating()) {
            return Ok(());
        }
        let showing = visible(desktop.list);
        if showing {
            if SetPropW(
                desktop.list,
                HIDDEN_BY_POMDESK,
                Some(HANDLE(desktop.view.0)),
            )
            .is_err()
            {
                self.report("无法暂时隐藏桌面图标。");
                return Ok(());
            }
            let _ = ShowWindow(desktop.list, SW_HIDE);
            if visible(desktop.list) {
                desktop.restore();
                self.report("无法暂时隐藏桌面图标。");
                return Ok(());
            }
        }
        self.quiet = Some(Hidden(showing.then_some(desktop)));
        self.hover = None;
        for panel in self.panels.values().filter(|p| p.live()) {
            let _ = ShowWindow(panel.hwnd, SW_HIDE);
        }
        Ok(())
    }

    pub(super) unsafe fn reveal_desktop(&mut self) {
        if self.quiet.take().is_some() {
            // The next paint will position and show only the surviving boxes.
            for panel in self.panels.values_mut() {
                panel.reposition();
            }
        }
    }
}

#[cfg(test)]
pub(super) unsafe fn verify_isolated(app: &mut Desk, root: HWND) {
    use windows::Win32::UI::Controls::*;
    assert!(app.lab && app.isolated);
    let class = w!("SHELLDLL_DefView");
    let module = host::module().unwrap();
    unsafe extern "system" fn test_view(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }
    let wc = WNDCLASSW {
        hInstance: module,
        lpszClassName: class,
        lpfnWndProc: Some(test_view),
        ..Default::default()
    };
    assert_ne!(RegisterClassW(&wc), 0);
    let wallpaper_class = w!("WorkerW");
    assert_ne!(
        RegisterClassW(&WNDCLASSW {
            lpszClassName: wallpaper_class,
            ..wc
        }),
        0
    );
    let child = |parent, name| {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            name,
            w!(""),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            800,
            600,
            Some(parent),
            None,
            Some(module),
            None,
        )
        .unwrap()
    };
    let view = child(root, class);
    let list = child(view, WC_LISTVIEWW);
    let wallpaper = child(root, wallpaper_class);
    let desktop = Desktop::find(root).unwrap();
    let saved = app.layout.clone();
    let shown = |app: &Desk, yes| {
        app.panels.len() == 3 && app.panels.values().all(|p| visible(p.hwnd) == yes)
    };
    assert!(shown(app, true));
    let pt = POINT { x: -1300, y: -7500 };
    assert!(!desktop.blank(app.panels.values().next().unwrap().hwnd, pt));
    assert!(desktop.blank(list, pt));
    assert!(!desktop.blank(wallpaper, pt));
    app.toggle_desktop(desktop).unwrap();
    app.paint(None).unwrap();
    assert!(shown(app, false) && !visible(list) && desktop.blank(view, pt));
    assert!(desktop.blank(wallpaper, pt));
    assert!(!desktop.blank(app.hub, pt));
    app.toggle_desktop(desktop).unwrap();
    assert!(shown(app, true) && visible(list));
    let _ = ShowWindow(list, SW_HIDE);
    app.toggle_desktop(desktop).unwrap();
    app.listen_desktop(false);
    app.paint(None).unwrap();
    assert!(shown(app, true) && !visible(list));
    recover(root);
    assert!(!visible(list));
    let _ = ShowWindow(list, SW_SHOWNA);
    app.toggle_desktop(desktop).unwrap();
    // Simulate the recovery path without letting the normal guard show the list.
    app.quiet.as_mut().unwrap().0 = None;
    recover(root);
    assert!(visible(list));
    app.reveal_desktop();
    app.paint(None).unwrap();
    assert_eq!(saved, app.layout);
    assert!(shown(app, true));
    DestroyWindow(wallpaper).unwrap();
    UnregisterClassW(wallpaper_class, Some(module)).unwrap();
    DestroyWindow(view).unwrap();
    UnregisterClassW(class, Some(module)).unwrap();
}
