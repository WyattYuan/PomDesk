use crate::{host, model::Note, ui};
use std::{
    mem::size_of,
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{DataExchange::*, Memory::*, Ole::CF_UNICODETEXT, Time::*},
        UI::{Controls::*, WindowsAndMessaging::*},
    },
};

const EPOCH_SECONDS: u64 = 11_644_473_600;
const TICKS: u64 = 10_000_000;
const TEXT: i32 = 121;
const WHEN: i32 = 122;

pub(super) fn local_time(unix: u64) -> Option<SYSTEMTIME> {
    let value = unix.checked_add(EPOCH_SECONDS)?.checked_mul(TICKS)?;
    let file = FILETIME {
        dwLowDateTime: value as u32,
        dwHighDateTime: (value >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&file, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(local)
}

fn unix_time(local: &SYSTEMTIME) -> Option<u64> {
    let mut utc = SYSTEMTIME::default();
    let mut file = FILETIME::default();
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut file).ok()?;
    }
    let ticks = (u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime);
    let unix = (ticks / TICKS).checked_sub(EPOCH_SECONDS)?;
    // Local times in a daylight-saving gap do not round-trip.
    let back = local_time(unix)?;
    let minute = |t: &SYSTEMTIME| (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute);
    (minute(&back) == minute(local)).then_some(unix)
}

fn split(text: &str, capacity: usize) -> std::result::Result<Vec<Note>, &'static str> {
    let mut notes = Vec::new();
    for line in text.split(['\r', '\n']).filter(|s| !s.trim().is_empty()) {
        if notes.len() == capacity {
            return Err("每个文本盒子最多可有 10000 条事项。");
        }
        if line.len() > 16384 || line.contains('\0') {
            return Err("单条事项过长或包含无效字符，请分行后重试。");
        }
        notes.push(Note {
            text: line.to_owned(),
            done: false,
            remind_at: None,
        });
    }
    if notes.is_empty() {
        return Err("请输入事项内容。");
    }
    Ok(notes)
}

unsafe fn clipboard_text(hwnd: HWND) -> Option<String> {
    OpenClipboard(Some(hwnd)).ok()?;
    let text = (|| {
        let handle = HGLOBAL(GetClipboardData(CF_UNICODETEXT.0 as _).ok()?.0);
        let len = GlobalSize(handle) / size_of::<u16>();
        let data = GlobalLock(handle).cast::<u16>();
        if data.is_null() {
            return None;
        }
        let wide = std::slice::from_raw_parts(data, len);
        let end = wide.iter().position(|v| *v == 0).unwrap_or(len);
        let text = String::from_utf16_lossy(&wide[..end]);
        let _ = GlobalUnlock(handle);
        Some(text)
    })();
    let _ = CloseClipboard();
    text
}

pub(super) unsafe fn paste(hwnd: HWND, capacity: usize) -> Option<Vec<Note>> {
    let text = clipboard_text(hwnd)?;
    match split(&text, capacity) {
        Ok(notes) => Some(notes),
        Err(message) => {
            ui::message(hwnd, message);
            None
        }
    }
}

struct Editor<'a> {
    panel: HWND,
    original: Option<&'a Note>,
    capacity: usize,
    result: Vec<Note>,
}

unsafe fn center(dialog: HWND, panel: HWND) {
    let mut owner = RECT::default();
    let mut rect = RECT::default();
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    let screen = MonitorFromWindow(panel, MONITOR_DEFAULTTONEAREST);
    if GetWindowRect(panel, &mut owner).is_err()
        || GetWindowRect(dialog, &mut rect).is_err()
        || !GetMonitorInfoW(screen, &mut monitor).as_bool()
    {
        return;
    }
    let work = monitor.rcWork;
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let x = ((owner.left + owner.right - width) / 2)
        .min(work.right - width)
        .max(work.left);
    let y = ((owner.top + owner.bottom - height) / 2)
        .min(work.bottom - height)
        .max(work.top);
    let _ = SetWindowPos(
        dialog,
        None,
        x,
        y,
        0,
        0,
        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
}

impl Editor<'_> {
    unsafe fn initialize(&self, h: HWND) -> Result<()> {
        center(h, self.panel);
        SetWindowTextW(
            h,
            if self.original.is_some() {
                w!("编辑事项")
            } else {
                w!("添加事项")
            },
        )?;
        let edit = GetDlgItem(Some(h), TEXT)?;
        SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(0)), None);
        if let Some(note) = self.original {
            SetWindowTextW(edit, &HSTRING::from(&note.text))?;
        }
        let picker = GetDlgItem(Some(h), WHEN)?;
        SendMessageW(
            picker,
            DTM_SETFORMATW,
            None,
            Some(LPARAM(w!("yyyy-MM-dd HH:mm").0 as _)),
        );
        let reminder = self.original.and_then(|n| n.remind_at);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if let Some(time) = local_time(reminder.unwrap_or(now + 3600)) {
            SendMessageW(
                picker,
                DTM_SETSYSTEMTIME,
                Some(WPARAM(GDT_VALID.0 as _)),
                Some(LPARAM(&raw const time as _)),
            );
        }
        if reminder.is_none() {
            SendMessageW(
                picker,
                DTM_SETSYSTEMTIME,
                Some(WPARAM(GDT_NONE.0 as _)),
                None,
            );
        }
        Ok(())
    }

    unsafe fn save(&mut self, h: HWND) -> std::result::Result<(), &'static str> {
        let edit = GetDlgItem(Some(h), TEXT).map_err(|_| "无法读取事项。")?;
        let mut buf = vec![0; GetWindowTextLengthW(edit) as usize + 1];
        let n = GetWindowTextW(edit, &mut buf);
        let mut notes = split(&String::from_utf16_lossy(&buf[..n as usize]), self.capacity)?;
        let picker = GetDlgItem(Some(h), WHEN).map_err(|_| "无法读取提醒时间。")?;
        let mut local = SYSTEMTIME::default();
        let status = SendMessageW(
            picker,
            DTM_GETSYSTEMTIME,
            None,
            Some(LPARAM(&raw mut local as _)),
        );
        notes[0].done = self.original.is_some_and(|note| note.done);
        notes[0].remind_at = match status.0 as u32 {
            v if v == GDT_NONE.0 => None,
            v if v == GDT_VALID.0 => {
                local.wSecond = 0;
                local.wMilliseconds = 0;
                Some(unix_time(&local).ok_or("提醒时间无效，请重新选择。")?)
            }
            _ => return Err("无法读取提醒时间。"),
        };
        self.result = notes;
        Ok(())
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, l.0);
        if (&*(l.0 as *const Editor)).initialize(hwnd).is_err() {
            let _ = EndDialog(hwnd, -1);
        }
        return 1;
    }
    if msg == WM_COMMAND {
        match w.0 & 0xffff {
            1 => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Editor;
                if let Some(editor) = ptr.as_mut() {
                    match editor.save(hwnd) {
                        Ok(()) => {
                            let _ = EndDialog(hwnd, 1);
                        }
                        Err(reason) => ui::message(hwnd, reason),
                    }
                }
                return 1;
            }
            2 => {
                let _ = EndDialog(hwnd, 0);
                return 1;
            }
            _ => {}
        }
    }
    0
}

pub(super) unsafe fn edit(
    panel: HWND,
    original: Option<&Note>,
    capacity: usize,
) -> Option<Vec<Note>> {
    let mut editor = Editor {
        panel,
        original,
        capacity,
        result: vec![],
    };
    let controls = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as _,
        dwICC: ICC_DATE_CLASSES,
    };
    if !InitCommonControlsEx(&controls).as_bool() {
        ui::message(panel, "无法加载日期时间控件。");
        return None;
    }
    // The panel is a child of Explorer. It must not become a modal dialog owner.
    let answer = DialogBoxParamW(
        Some(host::module().ok()?),
        PCWSTR(120 as *const u16),
        None,
        Some(procedure),
        LPARAM(&raw mut editor as _),
    );
    if answer == -1 {
        ui::message(panel, "无法打开事项编辑窗口。");
    }
    (answer == 1).then_some(editor.result)
}
