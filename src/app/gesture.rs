use std::mem::size_of;
use windows::Win32::{
    Foundation::{HWND, POINT},
    UI::{
        Input::{KeyboardAndMouse::*, *},
        WindowsAndMessaging::*,
    },
};

pub(super) unsafe fn register(hub: HWND, enabled: bool) -> windows::core::Result<()> {
    let mouse = RAWINPUTDEVICE {
        usUsagePage: 1, // Generic Desktop
        usUsage: 2,     // Mouse
        dwFlags: if enabled {
            RIDEV_INPUTSINK
        } else {
            RIDEV_REMOVE
        },
        hwndTarget: if enabled { hub } else { HWND::default() },
    };
    RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32)
}

unsafe fn mouse_flags(msg: &MSG) -> Option<u32> {
    let mut raw = RAWINPUT::default();
    let mut bytes = size_of::<RAWINPUT>() as u32;
    let read = GetRawInputData(
        HRAWINPUT(msg.lParam.0 as *mut _),
        RID_INPUT,
        Some(std::ptr::addr_of_mut!(raw).cast()),
        &mut bytes,
        size_of::<RAWINPUTHEADER>() as u32,
    );
    if read != size_of::<RAWINPUT>() as u32 || raw.header.dwType != RIM_TYPEMOUSE.0 {
        return None;
    }
    Some(raw.data.mouse.Anonymous.Anonymous.usButtonFlags.into())
}

#[derive(Clone, Copy)]
struct Click {
    pt: POINT,
    time: u32,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Pressed {
        start: Click,
        drag: POINT,
        second: bool,
    },
    Released(Click),
}

#[derive(Default)]
pub(super) struct Gesture(State);

impl Gesture {
    pub(super) unsafe fn input(&mut self, msg: &MSG, mut blank: impl FnMut(POINT) -> bool) -> bool {
        let Some(flags) = mouse_flags(msg) else {
            self.0 = State::Idle;
            return false;
        };
        // 移动包只比较屏幕坐标，拖出后移回也不能再算一次单击。
        self.check_drag(msg.pt);
        if flags == 0 {
            return false;
        }
        let (down, up, other) = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            (
                RI_MOUSE_RIGHT_BUTTON_DOWN,
                RI_MOUSE_RIGHT_BUTTON_UP,
                VK_LBUTTON,
            )
        } else {
            (
                RI_MOUSE_LEFT_BUTTON_DOWN,
                RI_MOUSE_LEFT_BUTTON_UP,
                VK_RBUTTON,
            )
        };
        if (flags != down && flags != up)
            || (flags == up && !matches!(self.0, State::Pressed { .. }))
            || [
                VK_CONTROL,
                VK_SHIFT,
                VK_MENU,
                VK_LWIN,
                VK_RWIN,
                other,
                VK_MBUTTON,
                VK_XBUTTON1,
                VK_XBUTTON2,
            ]
            .into_iter()
            .any(|key| super::key(key))
            || !blank(msg.pt)
        {
            self.0 = State::Idle;
            return false;
        }
        if flags == up {
            return self.release();
        }
        self.press(
            Click {
                pt: msg.pt,
                time: msg.time,
            },
            GetDoubleClickTime(),
            POINT {
                x: GetSystemMetrics(SM_CXDOUBLECLK),
                y: GetSystemMetrics(SM_CYDOUBLECLK),
            },
            POINT {
                x: GetSystemMetrics(SM_CXDRAG).max(1),
                y: GetSystemMetrics(SM_CYDRAG).max(1),
            },
        );
        false
    }

    fn check_drag(&mut self, pt: POINT) {
        if let State::Pressed { start, drag, .. } = self.0 {
            if start.pt.x.abs_diff(pt.x) >= drag.x as u32
                || start.pt.y.abs_diff(pt.y) >= drag.y as u32
            {
                self.0 = State::Idle;
            }
        }
    }

    fn press(&mut self, start: Click, interval: u32, area: POINT, drag: POINT) {
        // 系统双击矩形以第一次按下位置为中心，右边和下边不包含在内。
        let inside = |a: i32, b: i32, width: i32| {
            let width = width.max(1);
            (0..width).contains(&(b - a + width / 2))
        };
        let second = matches!(self.0, State::Released(first)
            if start.time.wrapping_sub(first.time) <= interval
                && inside(first.pt.x, start.pt.x, area.x)
                && inside(first.pt.y, start.pt.y, area.y));
        self.0 = State::Pressed {
            start,
            drag,
            second,
        };
    }

    fn release(&mut self) -> bool {
        match std::mem::take(&mut self.0) {
            State::Pressed { second: true, .. } => true,
            State::Pressed { start, .. } => {
                self.0 = State::Released(start);
                false
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: POINT = POINT { x: 4, y: 4 };

    fn press(g: &mut Gesture, x: i32, time: u32) {
        g.press(
            Click {
                pt: POINT { x, y: 0 },
                time,
            },
            500,
            SIZE,
            SIZE,
        );
    }

    #[test]
    fn double_click_survives_tick_wrap_and_fires_only_once() {
        let mut g = Gesture::default();
        press(&mut g, -100, u32::MAX - 100);
        assert!(!g.release());
        press(&mut g, -99, 50);
        assert!(g.release());
        press(&mut g, -100, 100);
        assert!(!g.release());
    }

    #[test]
    fn returning_after_a_drag_cancels_the_pair() {
        let mut g = Gesture::default();
        press(&mut g, 0, 0);
        g.release();
        press(&mut g, 0, 100);
        g.check_drag(POINT { x: 0, y: 4 });
        g.check_drag(POINT::default());
        assert!(!g.release());
    }

    #[test]
    fn distant_or_late_click_starts_a_new_pair() {
        for (x, time) in [(2, 100), (0, 501)] {
            let mut g = Gesture::default();
            press(&mut g, 0, 0);
            g.release();
            press(&mut g, x, time);
            assert!(!g.release());
            press(&mut g, x, time + 100);
            assert!(g.release());
        }
    }
}
