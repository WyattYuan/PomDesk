use crate::geometry::Point;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        System::{
            Com::*,
            DataExchange::{GetClipboardOwner, GetClipboardSequenceNumber},
            Ole::OleFlushClipboard,
            Threading::GetCurrentThreadId,
        },
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const FIRST: u32 = 1;
const LAST: u32 = 0x7fff;

thread_local! {
    static ACTIVE:RefCell<Option<IContextMenu>>=const{RefCell::new(None)};
}

// This window and the handler it forwards to always live on the same STA.
// Shell dialogs can disable their owner without disabling the desktop hub.
pub unsafe extern "system" fn owner_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_CLOSE {
        return LRESULT(0);
    }
    forward(m, w, l).unwrap_or_else(|| DefWindowProcW(h, m, w, l))
}

unsafe fn forward(m: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    match m {
        WM_INITMENUPOPUP | WM_MENUCHAR => {}
        WM_DRAWITEM | WM_MEASUREITEM if w.0 == 0 => {}
        _ => return None,
    }
    let menu = ACTIVE.with(|s| s.borrow().clone())?;
    if let Ok(v3) = menu.cast::<IContextMenu3>() {
        let mut result = LRESULT(0);
        v3.HandleMenuMsg2(m, w, l, Some(&mut result)).ok()?;
        Some(result)
    } else if m != WM_MENUCHAR {
        menu.cast::<IContextMenu2>()
            .ok()?
            .HandleMenuMsg(m, w, l)
            .ok()?;
        Some(LRESULT(isize::from(m != WM_INITMENUPOPUP)))
    } else {
        None
    }
}

pub(crate) unsafe fn items(paths: &[PathBuf]) -> Result<IShellItemArray> {
    struct Id(*mut Common::ITEMIDLIST);
    impl Drop for Id {
        fn drop(&mut self) {
            unsafe { ILFree(Some(self.0)) }
        }
    }
    let mut ids = Vec::with_capacity(paths.len());
    for path in paths {
        let mut pidl = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(path.as_os_str()), None, &mut pidl, 0, None)?;
        ids.push(Id(pidl));
    }
    let pointers = ids.iter().map(|v| v.0.cast_const()).collect::<Vec<_>>();
    SHCreateShellItemArrayFromIDLists(&pointers)
}

struct Menu {
    popup: HMENU,
    handler: IContextMenu,
}
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.popup);
        }
    }
}
impl Menu {
    unsafe fn load(paths: &[PathBuf], extended: bool) -> Result<Self> {
        let handler: IContextMenu = if let [path] = paths {
            let item: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
            item.BindToHandler(None, &BHID_SFUIObject)?
        } else {
            items(paths)?.BindToHandler(None, &BHID_SFUIObject)?
        };
        let menu = Self {
            popup: CreatePopupMenu()?,
            handler,
        };
        let flags = CMF_NORMAL
            | if paths.len() == 1 { CMF_CANRENAME } else { 0 }
            | if extended { CMF_EXTENDEDVERBS } else { 0 };
        menu.handler
            .QueryContextMenu(menu.popup, 0, FIRST, LAST, flags)
            .ok()?;
        if GetMenuItemCount(Some(menu.popup)) <= 0 {
            return Err(Error::from(E_FAIL));
        }
        Ok(menu)
    }
    unsafe fn verb(&self, offset: usize) -> String {
        let mut buf = [0u16; 128];
        if self
            .handler
            .GetCommandString(
                offset,
                GCS_VERBW,
                None,
                PSTR(buf.as_mut_ptr().cast()),
                buf.len() as u32,
            )
            .is_err()
        {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..buf.iter().position(|&n| n == 0).unwrap_or(buf.len())])
    }
    unsafe fn offsets(&self) -> impl Iterator<Item = usize> + '_ {
        (0..GetMenuItemCount(Some(self.popup)))
            .map(|i| GetMenuItemID(self.popup, i))
            .filter(|id| (FIRST..=LAST).contains(id))
            .map(|id| (id - FIRST) as usize)
    }
    unsafe fn choose(&self, owner: HWND, p: Point) -> Option<usize> {
        let previous = ACTIVE.with(|s| s.replace(Some(self.handler.clone())));
        let _ = SetForegroundWindow(owner);
        let command = TrackPopupMenu(
            self.popup,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            None,
            owner,
            None,
        )
        .0 as u32;
        ACTIVE.with(|s| s.replace(previous));
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        (FIRST..=LAST)
            .contains(&command)
            .then(|| (command - FIRST) as usize)
    }
    unsafe fn invoke(&self, owner: HWND, p: Point, offset: usize, directory: &Path) -> Result<()> {
        let work = HSTRING::from(directory.as_os_str());
        let mut flags = SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE;
        if GetKeyState(VK_CONTROL.0 as i32) < 0 {
            flags |= CMIC_MASK_CONTROL_DOWN
        }
        if GetKeyState(VK_SHIFT.0 as i32) < 0 {
            flags |= CMIC_MASK_SHIFT_DOWN
        }
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            fMask: flags,
            hwnd: owner,
            lpVerb: PCSTR(offset as *const u8),
            lpVerbW: PCWSTR(offset as *const u16),
            lpDirectoryW: PCWSTR(work.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: POINT { x: p.x, y: p.y },
            ..Default::default()
        };
        self.handler.InvokeCommand((&raw const info).cast())
    }
}
fn operation_flags(permanent: bool, delete: bool) -> FILEOPERATION_FLAGS {
    // Unit tests operate on disposable fixtures only. Do not add entries to
    // the user's Explorer undo history, recycle bin or show any dialogs.
    if cfg!(test) {
        return FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOFX_NOCOPYHOOKS;
    }
    if permanent {
        FILEOPERATION_FLAGS(0)
    } else if delete {
        FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD
    } else {
        FOF_ALLOWUNDO | FOFX_ADDUNDORECORD
    }
}

pub unsafe fn rename(
    owner: HWND,
    path: &Path,
    next: String,
    isolated: bool,
    verify: impl FnOnce() -> Result<()>,
) -> Result<Option<PathBuf>> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::from(E_INVALIDARG))?;
    let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
    if next == name {
        return Ok(None);
    }
    if next == "."
        || next == ".."
        || next.ends_with(['.', ' '])
        || next.is_empty()
        || next.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        || next.chars().any(char::is_control)
    {
        return Err(Error::new(E_INVALIDARG, "文件名无效"));
    }
    let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
    op.SetOwnerWindow(owner)?;
    // Hidden --lab profiles disappear at the end of the run. Never leave
    // their sample paths in the interactive Explorer undo stack.
    op.SetOperationFlags(if isolated && !cfg!(test) {
        FOF_SILENT | FOF_NOERRORUI | FOFX_NOCOPYHOOKS
    } else {
        operation_flags(false, false)
    })?;
    op.RenameItem(&item, &HSTRING::from(&next), None)?;
    verify()?;
    op.PerformOperations()?;
    let renamed = path.with_file_name(next);
    if op.GetAnyOperationsAborted()?.as_bool() || std::fs::symlink_metadata(&renamed).is_err() {
        return Ok(None);
    }
    Ok(Some(renamed))
}
pub unsafe fn inspect(paths: &[PathBuf]) -> Result<String> {
    let menu = Menu::load(paths, false)?;
    let verbs: Vec<_> = menu
        .offsets()
        .map(|offset| menu.verb(offset).to_lowercase())
        .filter(|s| {
            matches!(
                s.as_str(),
                "open" | "copy" | "cut" | "delete" | "rename" | "properties" | "openas" | "explore"
            )
        })
        .collect();
    Ok(verbs.join(","))
}
pub unsafe fn properties(owner: HWND, paths: &[PathBuf], point: Point) -> Result<()> {
    let path = paths.first().ok_or(Error::from(E_INVALIDARG))?;
    let menu = Menu::load(paths, false)?;
    let offset = menu
        .offsets()
        .find(|&i| menu.verb(i).eq_ignore_ascii_case("properties"))
        .ok_or_else(|| Error::new(E_FAIL, "当前选择没有属性命令"))?;
    menu.invoke(owner, point, offset, path.parent().unwrap_or(path))
}
pub enum Outcome {
    Cancelled,
    Invoked { changed: bool },
    Rename,
}
pub unsafe fn show(
    owner: HWND,
    paths: &[PathBuf],
    p: Point,
    extended: bool,
    verify: impl FnOnce() -> Result<()>,
) -> Result<Outcome> {
    let path = paths.first().ok_or(Error::from(E_INVALIDARG))?;
    let menu = Menu::load(paths, extended)?;
    let Some(offset) = menu.choose(owner, p) else {
        return Ok(Outcome::Cancelled);
    };
    let verb = menu.verb(offset);
    // Menu tracking can run an arbitrarily long modal loop.
    if verb.eq_ignore_ascii_case("rename") {
        verify()?;
        return Ok(Outcome::Rename);
    }
    let dir = path.parent().unwrap_or(path);
    let stamp = || std::fs::metadata(dir).and_then(|m| m.modified()).ok();
    let before = stamp();
    verify()?;
    let sequence = GetClipboardSequenceNumber();
    let result = menu.invoke(owner, p, offset, dir);
    // A Shell extension may leave delayed clipboard data owned by this
    // STA. Materialize it before the worker takes on a slow unrelated job.
    if GetClipboardSequenceNumber() != sequence
        && GetClipboardOwner()
            .is_ok_and(|h| GetWindowThreadProcessId(h, None) == GetCurrentThreadId())
    {
        let _ = OleFlushClipboard();
    }
    match result {
        Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(Outcome::Cancelled),
        result => result.map(|_| Outcome::Invoked {
            changed: before != stamp(),
        }),
    }
}

pub unsafe fn delete(
    owner: HWND,
    paths: &[PathBuf],
    permanent: bool,
    verify: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let selection = items(paths)?;
    let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
    op.SetOwnerWindow(owner)?;
    op.SetOperationFlags(operation_flags(permanent, true))?;
    op.DeleteItems(&selection)?;
    verify()?;
    op.PerformOperations()
}
pub unsafe fn reveal(path: &Path) -> Result<()> {
    let mut pidl = std::ptr::null_mut();
    SHParseDisplayName(&HSTRING::from(path), None, &mut pidl, 0, None)?;
    let result = SHOpenFolderAndSelectItems(pidl, None, 0);
    ILFree(Some(pidl));
    result
}
