use super::{
    Editor,
    boxes::BoxCommand,
    layout::{self, Palette},
};
use async_channel::Sender;
use gpui::{prelude::*, *};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    },
    UI::{
        HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GW_OWNER, GWLP_HWNDPARENT, GetClientRect, GetWindow, GetWindowRect,
            GetWindowThreadProcessId, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
            SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos,
            WM_MOUSEACTIVATE, WM_NCDESTROY,
        },
    },
};

pub(super) fn hwnd(win: &Window) -> Option<HWND> {
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(win).ok()?.as_raw() else {
        return None;
    };
    Some(HWND(raw.hwnd.get() as _))
}

fn own_popup(win: &Window, parent: HWND, target: &PopupTarget) -> bool {
    let Some(handle) = hwnd(win) else {
        return false;
    };
    // GPUI creates PopUp as a separate top-level window. Its owner must be
    // the editor on the same UI thread, never a window from another process.
    unsafe {
        let thread = GetWindowThreadProcessId(handle, None);
        if thread == 0 || GetWindowThreadProcessId(parent, None) != thread {
            return false;
        }
        SetWindowLongPtrW(handle, GWLP_HWNDPARENT, parent.0 as isize);
        GetWindow(handle, GW_OWNER) == Ok(parent)
            && SetWindowSubclass(handle, Some(menu_proc), 1, 0).as_bool()
            && target.show(handle).is_some()
    }
}

// Keep keyboard navigation in the editor even when the mouse selects a row.
// SAFETY: installed only on this thread's GPUI popup. No borrowed user data.
unsafe extern "system" fn menu_proc(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    unsafe {
        if message == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(window, Some(menu_proc), id);
        }
        DefSubclassProc(window, message, w, l)
    }
}

const WIDTH: f32 = 202.;
const ROW: f32 = 35.;
const PAD: f32 = 6.;
const DIVIDER: f32 = 9.;

pub(super) struct Popup {
    menu: Entity<CommandMenu>,
    anchor: Point<Pixels>,
    inline: bool,
    _activation: Subscription,
    result: Sender<BoxCommand>,
}

impl Popup {
    pub(super) fn key(&self, event: &KeyDownEvent, cx: &mut App) {
        self.menu.update(cx, |menu, cx| menu.key(event, cx));
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        // Also wakes the native window's owner when navigation removes the menu.
        self.result.close();
    }
}

struct CommandMenu {
    commands: Vec<BoxCommand>,
    selected: Option<usize>,
    palette: Palette,
    result: Sender<BoxCommand>,
    native: bool,
}

impl CommandMenu {
    fn size(&self) -> Size<Pixels> {
        let divider = self.commands.last().is_some_and(|c| c.danger());
        let rows = ROW * self.commands.len() as f32;
        size(
            px(WIDTH),
            px(rows + 2. * (PAD + 1.) + if divider { DIVIDER } else { 0. }),
        )
    }

    fn attach_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.native = true;
        let result = self.result.clone();
        window.on_window_should_close(cx, move |_, _| {
            result.close();
            true
        });
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let len = self.commands.len();
        match event.keystroke.key.as_str() {
            "escape" | "tab" => {
                self.result.close();
            }
            "enter" | "space" => {
                if let Some(index) = self.selected {
                    let _ = self.result.try_send(self.commands[index]);
                }
            }
            "down" | "up" | "home" | "end" => {
                self.selected = Some(match event.keystroke.key.as_str() {
                    "home" => 0,
                    "end" => len - 1,
                    "down" => self.selected.map_or(0, |i| (i + 1) % len),
                    _ => (self.selected.unwrap_or(0) + len - 1) % len,
                });
                cx.notify();
            }
            _ => {}
        }
    }
}

impl Render for CommandMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let alpha = if self.native { 0xc9 } else { 0xf6 };
        let mut panel = layout::popup(p)
            .size_full()
            .p(px(PAD))
            .rounded(px(11.))
            .bg(rgba((p.panel << 8) | alpha))
            .border_color(rgba((p.border << 8) | 0xb0))
            .font_family("Microsoft YaHei UI")
            .text_size(px(14.))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation());
        for (index, cmd) in self.commands.iter().copied().enumerate() {
            if cmd.danger() && index > 0 {
                panel = panel.child(
                    div()
                        .mx(px(6.))
                        .my(px((DIVIDER - 1.) / 2.))
                        .h(px(1.))
                        .bg(rgb(p.line)),
                );
            }
            let color = if cmd.danger() { p.red } else { p.text };
            panel = panel.child(
                layout::row()
                    .id(("box-command", index))
                    .h(px(ROW))
                    .px(px(10.))
                    .gap(px(11.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_color(rgb(color))
                    .when(self.selected == Some(index), |s| s.bg(rgb(p.hover)))
                    .on_mouse_move(cx.listener(move |menu, _, _, cx| {
                        if menu.selected != Some(index) {
                            menu.selected = Some(index);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |menu, _, _, cx| {
                        cx.stop_propagation();
                        let _ = menu.result.try_send(cmd);
                    }))
                    .child(layout::icon(cmd.icon(), 16.).text_color(rgb(color)))
                    .child(cmd.label()),
            );
        }
        panel
    }
}

// GPUI uses the chosen display's logical pixels for both bounds and work area.
fn place(anchor: Point<Pixels>, dim: Size<Pixels>, area: Bounds<Pixels>) -> Bounds<Pixels> {
    let gap = px(8.);
    let x = anchor.x - dim.width + px(18.);
    let mut y = anchor.y + px(15.);
    if y + dim.height + gap > area.bottom() {
        y = anchor.y - px(15.) - dim.height;
    }
    let x = x.min(area.right() - dim.width - gap).max(area.left() + gap);
    let y = y
        .min(area.bottom() - dim.height - gap)
        .max(area.top() + gap);
    Bounds::new(point(x, y), dim)
}

// The editor can straddle monitors. Convert the click from its client space
// exactly once, then use the scale and work area of the screen under the click.
struct PopupTarget {
    bounds: Bounds<Pixels>,
    dpi: u32,
}

impl PopupTarget {
    fn new(parent: HWND, pos: Point<Pixels>, owner_scale: f32, dim: Size<Pixels>) -> Option<Self> {
        let mut anchor = POINT {
            x: (f32::from(pos.x) * owner_scale).round() as i32,
            y: (f32::from(pos.y) * owner_scale).round() as i32,
        };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dpi, mut dpi_y) = (0, 0);
        // SAFETY: parent is the live GPUI editor. All output pointers are local.
        unsafe {
            ClientToScreen(parent, &mut anchor).ok().ok()?;
            let monitor = MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &mut info).ok().ok()?;
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y).ok()?;
        }
        if dpi == 0 || dpi != dpi_y {
            return None;
        }
        let dip = |v: i32| px(v as f32 * 96. / dpi as f32);
        let work = info.rcWork;
        let area = Bounds::new(
            point(dip(work.left), dip(work.top)),
            size(dip(work.right - work.left), dip(work.bottom - work.top)),
        );
        let bounds = place(point(dip(anchor.x), dip(anchor.y)), dim, area);
        Some(Self { bounds, dpi })
    }

    fn show(&self, popup: HWND) -> Option<()> {
        let device = |v: Pixels| (f32::from(v) * self.dpi as f32 / 96.).round() as i32;
        let x = device(self.bounds.left());
        let y = device(self.bounds.top());
        let width = device(self.bounds.size.width);
        let height = device(self.bounds.size.height);
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
        // GPUI creates the HWND on the default monitor. The first move can
        // synchronously apply a WM_DPICHANGED suggested rect. Measure the
        // actual non-client frame again on the target before making it visible.
        // SAFETY: this is our hidden, same-thread popup. No HWND takes focus.
        unsafe {
            for pass in 0..=2 {
                let mut outer = RECT::default();
                let mut client = RECT::default();
                let mut origin = POINT::default();
                GetWindowRect(popup, &mut outer).ok()?;
                GetClientRect(popup, &mut client).ok()?;
                ClientToScreen(popup, &mut origin).ok().ok()?;
                if (origin.x, origin.y, client.right, client.bottom) == (x, y, width, height)
                    && GetDpiForWindow(popup) == self.dpi
                {
                    return SetWindowPos(
                        popup,
                        None,
                        0,
                        0,
                        0,
                        0,
                        flags | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                    )
                    .ok();
                }
                if pass == 2 {
                    break;
                }
                SetWindowPos(
                    popup,
                    None,
                    x + outer.left - origin.x,
                    y + outer.top - origin.y,
                    width + outer.right - outer.left - client.right,
                    height + outer.bottom - outer.top - client.bottom,
                    flags,
                )
                .ok()?;
            }
        }
        None
    }
}

pub(super) fn open(
    editor: &mut Editor,
    id: Option<u64>,
    pos: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<Editor>,
) {
    let commands = editor.box_commands(id);
    if commands.is_empty() {
        return;
    }
    let (result, receiver) = async_channel::bounded(1);
    let menu = cx.new(|_| CommandMenu {
        commands,
        selected: None,
        palette: editor.palette(),
        result: result.clone(),
        native: false,
    });
    let target = hwnd(window)
        .filter(|_| std::env::var_os("POMDESK_OFFSCREEN").is_none() && window.is_window_active())
        .and_then(|parent| {
            PopupTarget::new(parent, pos, window.scale_factor(), menu.read(cx).size())
                .map(|target| (parent, target))
        });
    let pending = target.map(|(parent, target)| {
        let options = WindowOptions {
            kind: WindowKind::PopUp,
            window_background: WindowBackgroundAppearance::Blurred,
            window_bounds: Some(WindowBounds::Windowed(target.bounds)),
            display_id: window.display(cx).map(|d| d.id()),
            titlebar: None,
            is_movable: false,
            is_minimizable: false,
            is_resizable: false,
            focus: false,
            show: false,
            ..Default::default()
        };
        let view = menu.clone();
        cx.open_window(options, move |win, cx| {
            if own_popup(win, parent, &target) {
                // WM_SIZE and WM_DPICHANGED can arrive before GPUI installs its callbacks.
                win.bounds_changed(cx);
                view.update(cx, |m, cx| m.attach_popup(win, cx));
            }
            view
        })
    });
    window.focus(&editor.focus, cx);
    let dismiss = result.clone();
    let activation = cx.observe_window_activation(window, move |_, win, _| {
        if !win.is_window_active() {
            dismiss.close();
        }
    });
    editor.box_popup = Some(Popup {
        _activation: activation,
        menu: menu.clone(),
        anchor: pos,
        inline: pending.is_none(),
        result,
    });
    cx.notify();

    cx.spawn_in(window, async move |owner, cx| {
        let current =
            |editor: &mut Editor| editor.box_popup.as_ref().is_some_and(|p| p.menu == menu);
        let mut native = None;
        if let Some(task) = pending {
            match task.await {
                Ok(handle)
                    if handle
                        .update(cx, |m, win, _| m.native && !win.is_window_active())
                        .unwrap_or(false) =>
                {
                    #[cfg(feature = "snapshots")]
                    if std::env::var_os("POMDESK_CAPTURE_MENU").is_some() {
                        // Wait for GPUI to consume the pending DPI and resize callbacks.
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(110))
                            .await;
                        let _ = cx.update_window(handle.into(), |_, win, cx| {
                            super::lab::capture_native_menu(win, cx, id.is_none());
                        });
                    }
                    native = Some(handle);
                }
                failed => {
                    if let Ok(handle) = failed {
                        let _ = handle.update(cx, |_, win, _| win.remove_window());
                    }
                    let _ = owner.update_in(cx, |editor, _, cx| {
                        if current(editor) {
                            menu.update(cx, |m, _| m.native = false);
                            editor.box_popup.as_mut().unwrap().inline = true;
                            cx.notify();
                        }
                    });
                }
            }
        }
        // Exactly one receiver consumes a selection, including competing blur/click events.
        let command = receiver.recv().await.ok();
        if let Some(handle) = native {
            let _ = handle.update(cx, |_, win, _| win.remove_window());
        }
        let _ = owner.update_in(cx, |editor, win, cx| {
            if !current(editor) {
                return;
            }
            editor.box_popup = None;
            // Retire the modal backdrop's hit targets before the next input.
            // Background desktops can throttle normal frame requests.
            if native.is_some() {
                win.defer(cx, |win, cx| {
                    win.refresh();
                    win.draw(cx).clear(cx);
                });
            }
            win.focus(&editor.focus, cx);
            cx.notify();
            if let Some(command) = command {
                editor.execute_box_command(id, command, win, cx);
            }
        });
    })
    .detach();
}

pub(super) fn overlay(editor: &Editor, window: &Window, cx: &Context<Editor>) -> Div {
    let Some(popup) = &editor.box_popup else {
        return div();
    };
    let result = popup.result.clone();
    let backdrop = div()
        .absolute()
        .inset_0()
        .occlude()
        .on_any_mouse_down(move |_, _, cx| {
            cx.stop_propagation();
            result.close();
        });
    if !popup.inline {
        return backdrop;
    }
    let bounds = place(
        popup.anchor,
        popup.menu.read(cx).size(),
        Bounds::new(Point::default(), window.viewport_size()),
    );
    backdrop.child(
        div()
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .child(popup.menu.clone()),
    )
}
