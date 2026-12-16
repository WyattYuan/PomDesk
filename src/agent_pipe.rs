//! One local, length-prefixed JSON exchange per connection. Only the worker
//! waits on the pipe. The window message carries no pointers or commands.
#![allow(dead_code)] // The host and the CLI each use one half of this module.

use serde_json::Value;
use std::{
    io::{self, Error, ErrorKind, Result},
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
use windows::{
    core::{w, Owned, HSTRING, PWSTR},
    Win32::{
        Foundation::*,
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
        System::{Pipes::*, SystemInformation::GetTickCount64, Threading::*, IO::*},
        UI::WindowsAndMessaging::*,
    },
};

const LIMIT: usize = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);
const HANDSHAKE: Duration = Duration::from_secs(5);

pub struct Call {
    pub request: Value,
    pub reply: Sender<Value>,
    pub deadline: Instant,
}

fn name(pid: u32) -> HSTRING {
    HSTRING::from(format!(r"\\.\pipe\PomDesk.Agent.1.{pid}"))
}

// Compare the process user on both ends in addition to restricting the DACL.
// TokenUser stores its SID in the supplied buffer, which must remain aligned.
unsafe fn identity(pid: u32) -> Result<(String, u32)> {
    let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
    let mut token = HANDLE::default();
    OpenProcessToken(*process, TOKEN_QUERY, &mut token)?;
    let token = Owned::new(token);
    let mut len = 0;
    let mut data = [0usize; 64];
    GetTokenInformation(
        *token,
        TokenUser,
        Some(data.as_mut_ptr().cast()),
        size_of_val(&data) as u32,
        &mut len,
    )?;
    let mut session = 0u32;
    GetTokenInformation(
        *token,
        TokenSessionId,
        Some((&raw mut session).cast()),
        4,
        &mut len,
    )?;
    let mut sid = PWSTR::null();
    ConvertSidToStringSidW((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut sid)?;
    let _sid = Owned::new(HLOCAL(sid.0.cast()));
    Ok((String::from_utf16_lossy(sid.as_wide()), session))
}

unsafe fn create(sid: &str) -> Result<OwnedHandle> {
    let sddl = HSTRING::from(format!("D:P(A;;GA;;;{sid})"));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    ConvertStringSecurityDescriptorToSecurityDescriptorW(
        &sddl,
        SDDL_REVISION_1,
        &mut descriptor,
        None,
    )?;
    let _descriptor = Owned::new(HLOCAL(descriptor.0));
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        ..Default::default()
    };
    let h = CreateNamedPipeW(
        &name(std::process::id()),
        PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
        PIPE_REJECT_REMOTE_CLIENTS,
        1,
        65536,
        65536,
        0,
        Some(&attributes),
    );
    if h.is_invalid() {
        return Err(Error::last_os_error());
    }
    Ok(OwnedHandle::from_raw_handle(h.0))
}

fn remaining(end: Instant) -> Result<u32> {
    let ms = end.saturating_duration_since(Instant::now()).as_millis();
    if ms == 0 {
        return Err(ErrorKind::TimedOut.into());
    }
    Ok(ms.min(u128::from(INFINITE - 1)) as u32)
}

struct Pipe {
    handle: HANDLE,
    event: Owned<HANDLE>,
}

impl Pipe {
    unsafe fn new(handle: HANDLE) -> Result<Self> {
        Ok(Self {
            handle,
            event: Owned::new(CreateEventW(None, true, false, None)?),
        })
    }

    // Exactly one operation is outstanding. On timeout drain cancellation
    // before either the OVERLAPPED or the borrowed buffer leaves this frame.
    unsafe fn run(
        &self,
        deadline: Option<Instant>,
        start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> Result<usize> {
        let timeout = deadline.map(remaining).transpose()?.unwrap_or(INFINITE);
        ResetEvent(*self.event)?;
        let mut op = OVERLAPPED {
            hEvent: *self.event,
            ..Default::default()
        };
        if let Err(e) = start(&raw mut op) {
            if e.code() == ERROR_PIPE_CONNECTED.to_hresult() && deadline.is_none() {
                return Ok(0);
            }
            if e.code() != ERROR_IO_PENDING.to_hresult() {
                return Err(e.into());
            }
            if WaitForSingleObject(*self.event, timeout) != WAIT_OBJECT_0 {
                let _ = CancelIoEx(self.handle, Some(&op));
                let _ = GetOverlappedResult(self.handle, &op, &mut 0, true);
                return Err(ErrorKind::TimedOut.into());
            }
        }
        let mut count = 0;
        GetOverlappedResult(self.handle, &op, &mut count, true)?;
        Ok(count as usize)
    }

    unsafe fn read(&self, mut dst: &mut [u8], end: Instant) -> Result<()> {
        while !dst.is_empty() {
            let n = self.run(Some(end), |op| {
                ReadFile(self.handle, Some(dst), None, Some(op))
            })?;
            if n == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            dst = &mut dst[n..];
        }
        Ok(())
    }

    unsafe fn write(&self, mut src: &[u8], end: Instant) -> Result<()> {
        while !src.is_empty() {
            let n = self.run(Some(end), |op| {
                WriteFile(self.handle, Some(src), None, Some(op))
            })?;
            if n == 0 {
                return Err(ErrorKind::WriteZero.into());
            }
            src = &src[n..];
        }
        Ok(())
    }

    unsafe fn receive(&self, end: Instant) -> Result<Value> {
        let mut header = [0; 4];
        self.read(&mut header, end)?;
        let size = u32::from_le_bytes(header) as usize;
        if size == 0 || size > LIMIT {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; size];
        self.read(&mut bytes, end)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    unsafe fn send(&self, value: &Value, end: Instant) -> Result<()> {
        let bytes = serde_json::to_vec(value)?;
        if bytes.len() > LIMIT {
            return Err(Error::new(ErrorKind::InvalidData, "请求或响应超过 4 MiB"));
        }
        self.write(&(bytes.len() as u32).to_le_bytes(), end)?;
        self.write(&bytes, end)
    }

    unsafe fn serve(
        &self,
        owner: &(String, u32),
        hub: HWND,
        message: u32,
        tx: &Sender<Call>,
    ) -> Result<()> {
        let mut pid = 0;
        let mut session = 0;
        GetNamedPipeClientProcessId(self.handle, &mut pid)?;
        GetNamedPipeClientSessionId(self.handle, &mut session)?;
        if session != owner.1 || identity(pid)? != *owner {
            return Err(ErrorKind::PermissionDenied.into());
        }
        // Use the same machine's monotonic clock. Time already spent waiting
        // for another caller must not extend the lifetime of queued edits.
        let handshake = Instant::now() + HANDSHAKE;
        let mut expires = [0; 8];
        self.read(&mut expires, handshake)?;
        let budget = u64::from_le_bytes(expires).saturating_sub(GetTickCount64());
        let deadline = Instant::now() + Duration::from_millis(budget).min(TIMEOUT);
        let request = self.receive(handshake.min(deadline))?;
        remaining(deadline)?;
        let (reply, answer) = mpsc::channel();
        tx.send(Call {
            request,
            reply,
            deadline,
        })
        .map_err(|_| ErrorKind::BrokenPipe)?;
        PostMessageW(Some(hub), message, WPARAM(0), LPARAM(0))?;
        let value = answer
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| ErrorKind::TimedOut)?;
        self.send(&value, deadline)?;
        // DisconnectNamedPipe discards pending bytes. Wait for the reader's
        // acknowledgement instead of an unbounded FlushFileBuffers.
        self.read(&mut [0u8], deadline.min(Instant::now() + HANDSHAKE))
    }
}

pub fn listen(hub: isize, message: u32) -> Result<Receiver<Call>> {
    let owner = unsafe { identity(std::process::id())? };
    let handle = unsafe { create(&owner.0)? };
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("pomdesk-agent".into())
        .spawn(move || unsafe {
            let Ok(pipe) = Pipe::new(HANDLE(handle.as_raw_handle())) else {
                return;
            };
            loop {
                if let Err(e) = pipe.run(None, |op| ConnectNamedPipe(pipe.handle, Some(op))) {
                    if e.raw_os_error() != Some(ERROR_NO_DATA.to_hresult().0) {
                        break;
                    }
                } else {
                    let _ = pipe.serve(&owner, HWND(hub as _), message, &tx);
                }
                if DisconnectNamedPipe(pipe.handle).is_err() {
                    break;
                }
            }
        })?;
    Ok(rx)
}

pub fn request(lab: Option<&str>, request: Value) -> io::Result<Value> {
    let expires = unsafe { GetTickCount64() } + TIMEOUT.as_millis() as u64;
    let end = Instant::now() + TIMEOUT;
    let key = lab.map_or_else(
        || "default".into(),
        |s| format!("lab-{}", s.to_ascii_lowercase()),
    );
    let title = HSTRING::from(format!("PomDesk · {key}"));
    unsafe {
        let hub = FindWindowW(w!("PomDesk.Control.1"), &title)
            .map_err(|_| Error::new(ErrorKind::NotFound, "找不到当前桌面的 PomDesk 实例"))?;
        let mut pid = 0;
        GetWindowThreadProcessId(hub, Some(&mut pid));
        let owner = identity(std::process::id())?;
        if pid == 0 || identity(pid)? != owner {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let path = name(pid);
        let handle = loop {
            match CreateFileW(
                &path,
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            ) {
                Ok(h) => break Owned::new(h),
                Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => {
                    WaitNamedPipeW(&path, remaining(end)?).ok()?;
                }
                Err(e) => return Err(e.into()),
            }
        };
        let mut server = 0;
        let mut session = 0;
        GetNamedPipeServerProcessId(*handle, &mut server)?;
        GetNamedPipeServerSessionId(*handle, &mut session)?;
        if server != pid || session != owner.1 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let pipe = Pipe::new(*handle)?;
        pipe.write(&expires.to_le_bytes(), end)?;
        pipe.send(&request, end)?;
        let response = pipe.receive(end)?;
        let _ = pipe.write(&[1], end);
        Ok(response)
    }
}
