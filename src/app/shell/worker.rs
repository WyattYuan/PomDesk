//! One reusable Shell STA. A command is never run from a window procedure:
//! a dialog, extension or menu can dispatch nested messages during a command.
use super::{host, Scope, Work};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{mpsc, Arc},
    thread,
};
use windows::{
    core::{Error, Result},
    Win32::{
        Foundation::*,
        System::{
            Ole::{OleInitialize, OleUninitialize},
            Threading::{CreateEventW, SetEvent, INFINITE},
        },
        UI::WindowsAndMessaging::*,
    },
};

pub(super) struct Worker {
    pub pending: Option<Scope>,
    tx: Option<mpsc::Sender<Work>>,
    rx: mpsc::Receiver<super::Reply>,
    wake: Arc<OwnedHandle>,
    thread: thread::JoinHandle<()>,
}

impl Worker {
    pub fn start(hub: HWND) -> Result<Self> {
        let hub = hub.0 as isize;
        let wake = Arc::new(unsafe {
            OwnedHandle::from_raw_handle(CreateEventW(None, false, false, None)?.0)
        });
        let ready = wake.clone();
        let (tx, jobs) = mpsc::channel();
        let (out, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("file-shell".into())
            .spawn(move || {
                // Notify even if initialization fails or the STA exits unexpectedly.
                let _notify = Notify(hub);
                let result = unsafe { run(hub, &ready, jobs, &out) };
                if let Err(error) = result {
                    let _ = out.send(Err(format!("系统文件操作线程不可用。{error}")));
                }
                drop(out);
            })
            .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        Ok(Self {
            pending: None,
            tx: Some(tx),
            rx,
            wake,
            thread,
        })
    }

    pub fn submit(&mut self, scope: Scope, job: Work) -> Result<()> {
        debug_assert!(self.pending.is_none());
        self.tx
            .as_ref()
            .unwrap()
            .send(job)
            .map_err(|_| Error::from(E_FAIL))?;
        self.pending = Some(scope);
        unsafe { SetEvent(HANDLE(self.wake.as_raw_handle())) }
    }

    pub fn take(&mut self) -> Option<super::Reply> {
        self.pending.as_ref()?;
        let result = match self.rx.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("系统文件操作意外停止，请检查原文件。".into())
            }
        };
        self.pending = None;
        Some(result)
    }

    pub fn alive(&self) -> bool {
        self.pending.is_some() || !self.thread.is_finished()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.tx.take();
        unsafe {
            let _ = SetEvent(HANDLE(self.wake.as_raw_handle()));
        }
    }
}

struct Notify(isize);
impl Drop for Notify {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.0 as _)),
                host::SHELL_DONE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { OleUninitialize() }
    }
}

unsafe fn create_owner() -> Result<HWND> {
    CreateWindowExW(
        WS_EX_TOOLWINDOW,
        host::FILE_OWNER,
        windows::core::w!("PomDesk"),
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        Some(host::module()?),
        None,
    )
}

unsafe fn run(
    hub: isize,
    wake: &OwnedHandle,
    jobs: mpsc::Receiver<Work>,
    out: &mpsc::Sender<super::Reply>,
) -> Result<()> {
    OleInitialize(None)?;
    let _apartment = Apartment;
    let owner = create_owner()?;
    let handles = [HANDLE(wake.as_raw_handle())];
    let mut msg = MSG::default();
    let result = 'pump: loop {
        match MsgWaitForMultipleObjectsEx(
            Some(&handles),
            INFINITE,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        ) {
            WAIT_OBJECT_0 => {
                let Ok(job) = jobs.try_recv() else {
                    break Ok(());
                };
                let reply = job.run(owner);
                if out.send(reply).is_err() {
                    break Ok(());
                }
                drop(Notify(hub));
            }
            WAIT_FAILED => break Err(Error::from_thread()),
            _ => {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        break 'pump Ok(());
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    };
    let _ = DestroyWindow(owner);
    result
}

#[cfg(test)]
#[test]
#[ignore = "requires a private Windows desktop for a real Shell popup"]
fn native_menu_cancels_on_private_desktop() {
    use crate::{file_menu, geometry::Point};
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::{
        core::{HSTRING, PCWSTR},
        Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId},
    };
    static SEEN: AtomicBool = AtomicBool::new(false);
    unsafe extern "system" fn dismiss(h: HWND, _: u32, _: usize, _: u32) {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(GetCurrentThreadId(), &mut info).is_ok()
            && info.flags.contains(GUI_INMENUMODE)
            && info.hwndMenuOwner == h
        {
            SEEN.store(true, Ordering::Relaxed);
        }
        let _ = EndMenu();
    }
    let sample = tempfile::tempdir().unwrap();
    let path = sample.path().join("menu.txt");
    std::fs::write(&path, b"unchanged").unwrap();
    unsafe {
        let name = HSTRING::from(format!("PomDesk-menu-{}", std::process::id()));
        let desktop = CreateDesktopW(
            &name,
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS::default(),
            DESKTOP_CREATEWINDOW.0
                | DESKTOP_CREATEMENU.0
                | DESKTOP_READOBJECTS.0
                | DESKTOP_WRITEOBJECTS.0,
            None,
        )
        .unwrap();
        let handle = desktop.0 as isize;
        let file = path.clone();
        let thread = thread::spawn(move || {
            SetThreadDesktop(HDESK(handle as _)).unwrap();
            OleInitialize(None).unwrap();
            let _apartment = Apartment;
            let hub = host::create_hub(&name).unwrap();
            let owner = create_owner().unwrap();
            assert_ne!(owner, hub);
            assert_ne!(SetTimer(Some(owner), 1, 50, Some(dismiss)), 0);
            let result = file_menu::show(owner, &[file], Point::new(20, 20), false, || {
                Err(E_ABORT.into())
            });
            let _ = KillTimer(Some(owner), 1);
            DestroyWindow(owner).unwrap();
            host::destroy_hub(hub);
            assert!(matches!(result, Ok(file_menu::Outcome::Cancelled)));
            assert!(SEEN.load(Ordering::Relaxed));
        });
        let result = thread.join();
        CloseDesktop(desktop).unwrap();
        result.unwrap();
    }
    assert_eq!(std::fs::read(path).unwrap(), b"unchanged");
}
