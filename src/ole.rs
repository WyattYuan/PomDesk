//! Hover reports a proposed effect. Drop only queues local paths, with the
//! identities captured on entry. The worker rechecks them before any writes.
//! For target-owned moves, both the returned effect and the Shell performed
//! effect stay NONE. A source must never delete a file on our behalf. Outbound
//! drags similarly leave any file operations to the receiving application.
mod outbound;
use crate::transfer::{Action, Origins};
pub use outbound::Flight;
use std::{
    cell::RefCell,
    mem::size_of,
    path::{Component, PathBuf, Prefix},
    rc::Rc,
};
use windows::{
    core::{implement, Ref, Result, BOOL, HRESULT, HSTRING},
    Win32::{
        Foundation::{
            DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, E_INVALIDARG,
            E_POINTER, HGLOBAL, HWND, POINT, POINTL, S_OK,
        },
        Graphics::Gdi::ScreenToClient,
        Storage::FileSystem::GetDriveTypeW,
        System::{
            Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL},
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{
                DoDragDrop, IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl,
                RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT,
                DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, MK_ALT,
            },
            SystemServices::{
                MK_CONTROL, MK_LBUTTON, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS, SFGAO_CANCOPY,
                SFGAO_CANLINK, SFGAO_CANMOVE,
            },
        },
        UI::Shell::{
            BHID_DataObject, DragQueryFileW, CFSTR_PERFORMEDDROPEFFECT, DROPFILES, HDROP,
            SIATTRIBFLAGS_AND,
        },
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub right: bool,
    allowed: DROPEFFECT,
}

fn effect(action: Action) -> DROPEFFECT {
    match action {
        Action::Move => DROPEFFECT_MOVE,
        Action::Copy => DROPEFFECT_COPY,
        Action::Link => DROPEFFECT_LINK,
    }
}

impl Keys {
    pub fn internal(ctrl: bool, shift: bool, alt: bool, right: bool) -> Self {
        Self {
            ctrl,
            shift,
            alt,
            right,
            allowed: DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK,
        }
    }

    pub fn allows(self, action: Action) -> bool {
        self.allowed.0 & effect(action).0 != 0
    }

    pub fn action(self, default: Action) -> Option<Action> {
        if self.right {
            // This is only a preview. The host will offer allowed choices.
            return [default, Action::Copy, Action::Move, Action::Link]
                .into_iter()
                .find(|a| self.allows(*a));
        }
        let requested = if self.alt || self.ctrl && self.shift {
            Action::Link
        } else if self.ctrl {
            Action::Copy
        } else if self.shift {
            Action::Move
        } else if default == Action::Move && !self.allows(Action::Move) {
            // A sender may allow exporting a copy but forbid moving its file.
            // Only relax the implicit move. Never substitute a destructive action.
            Action::Copy
        } else {
            default
        };
        self.allows(requested).then_some(requested)
    }
}

pub enum Event<'a> {
    Hover {
        x: i32,
        y: i32,
        paths: &'a [PathBuf],
        keys: Keys,
    },
    Leave,
    Drop {
        x: i32,
        y: i32,
        paths: Vec<PathBuf>,
        keys: Keys,
        origins: Origins,
    },
}

#[must_use]
pub struct Registration(HWND, #[cfg(test)] pub IDropTarget);

impl Drop for Registration {
    fn drop(&mut self) {
        unsafe {
            let _ = RevokeDragDrop(self.0);
        }
    }
}

/// # Safety
/// Call on the OLE-initialized thread owning the window. Drop the registration
/// on that thread before destroying the window or uninitializing OLE.
pub unsafe fn register(
    hwnd: HWND,
    callback: impl Fn(Event<'_>) -> Option<Action> + 'static,
) -> Result<Registration> {
    let target: IDropTarget = Target {
        hwnd,
        offer: RefCell::new(None),
        callback: Box::new(callback),
    }
    .into();
    RegisterDragDrop(hwnd, &target)?;
    Ok(Registration(
        hwnd,
        #[cfg(test)]
        target,
    ))
}

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

pub(crate) fn paths(data: &IDataObject) -> Option<Vec<PathBuf>> {
    unsafe { take_files(data.GetData(&format()).ok()?, 10_000) }
}

unsafe fn take_files(mut medium: STGMEDIUM, limit: u32) -> Option<Vec<PathBuf>> {
    let result = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        read_files(medium.u.hGlobal, limit)
    } else {
        None
    };
    ReleaseStgMedium(&mut medium);
    result
}

unsafe fn read_files(memory: HGLOBAL, limit: u32) -> Option<Vec<PathBuf>> {
    let size = GlobalSize(memory);
    if !(size_of::<DROPFILES>() + 2..=32 * 1024 * 1024).contains(&size) {
        return None;
    }
    let ptr = GlobalLock(memory).cast::<u8>();
    if ptr.is_null() {
        return None;
    }
    let header = ptr.cast::<DROPFILES>().read_unaligned();
    let offset = header.pFiles as usize;
    let wide = header.fWide;
    // Bound the double-terminated list before passing it to the Shell.
    let valid = if !(size_of::<DROPFILES>()..size).contains(&offset) {
        false
    } else if wide.as_bool() {
        offset.is_multiple_of(2)
            && std::slice::from_raw_parts(ptr.add(offset).cast::<u16>(), (size - offset) / 2)
                .windows(2)
                .any(|pair| pair == [0, 0])
    } else {
        std::slice::from_raw_parts(ptr.add(offset), size - offset)
            .windows(2)
            .any(|pair| pair == [0, 0])
    };
    let _ = GlobalUnlock(memory);
    if !valid {
        return None;
    }
    let drop = HDROP(memory.0);
    let count = DragQueryFileW(drop, u32::MAX, None);
    if !(1..=limit).contains(&count) {
        return None;
    }
    let mut files = Vec::with_capacity(count as usize);
    let mut buf = Vec::new();
    for i in 0..count {
        let len = DragQueryFileW(drop, i, None);
        if !(1..=32_767).contains(&len) {
            return None;
        }
        buf.resize(len as usize + 1, 0);
        if DragQueryFileW(drop, i, Some(&mut buf)) != len {
            return None;
        }
        let path = PathBuf::from(String::from_utf16(&buf[..len as usize]).ok()?);
        if !path.is_absolute() {
            return None;
        }
        files.push(path);
    }
    Some(files)
}

struct Offer {
    paths: Vec<PathBuf>,
    origins: Origins,
    right: bool,
    allowed: DROPEFFECT,
}

fn local_paths(data: &IDataObject) -> Option<Vec<PathBuf>> {
    // Do not synchronously probe network shares or unbounded selections on
    // either STA. Resolve each local drive once, before opening any handles.
    let paths = unsafe { take_files(data.GetData(&format()).ok()?, 2048)? };
    let mut checked = [false; 256];
    for path in &paths {
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return None;
        };
        let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
            return None;
        };
        if !checked[drive as usize] {
            let root = HSTRING::from(format!("{}:\\", drive as char));
            // DRIVE_REMOVABLE, DRIVE_FIXED and DRIVE_RAMDISK.
            if !matches!(unsafe { GetDriveTypeW(&root) }, 2 | 3 | 6) {
                return None;
            }
            checked[drive as usize] = true;
        }
    }
    Some(paths)
}

impl Offer {
    fn capture(data: &IDataObject, flags: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT) -> Option<Self> {
        if unsafe { data.QueryGetData(&format()) } != S_OK {
            return None;
        }
        let paths = local_paths(data)?;
        let origins = Origins::capture(&paths).ok()?;
        Some(Self {
            paths,
            origins,
            right: flags.contains(MK_RBUTTON),
            allowed,
        })
    }

    fn keys(&self, flags: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT) -> Keys {
        Keys {
            ctrl: flags.contains(MK_CONTROL),
            shift: flags.contains(MK_SHIFT),
            alt: flags.0 & MK_ALT != 0,
            right: self.right || flags.contains(MK_RBUTTON),
            allowed: self.allowed & allowed,
        }
    }
}

#[implement(IDropTarget, Agile = false)]
struct Target {
    hwnd: HWND,
    offer: RefCell<Option<Rc<Offer>>>,
    callback: Box<dyn Fn(Event<'_>) -> Option<Action>>,
}

impl Target {
    fn hover(&self, pt: &POINTL, offer: &Offer, keys: Keys) -> Option<(POINT, Action)> {
        let mut p = POINT { x: pt.x, y: pt.y };
        if !unsafe { ScreenToClient(self.hwnd, &mut p) }.as_bool() {
            return None;
        }
        let action = (self.callback)(Event::Hover {
            x: p.x,
            y: p.y,
            paths: &offer.paths,
            keys,
        })?;
        keys.allows(action).then_some((p, action))
    }

    fn deliver(
        &self,
        data: &IDataObject,
        flags: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        allowed: DROPEFFECT,
    ) -> Option<Action> {
        let offer = self.offer.take()?;
        let keys = offer.keys(flags, allowed);
        let (p, requested) = self.hover(pt, &offer, keys)?;
        let paths = local_paths(data)?;
        if offer.paths != paths || Origins::capture(&paths).ok()? != offer.origins {
            return None;
        }
        let action = (self.callback)(Event::Drop {
            x: p.x,
            y: p.y,
            paths,
            keys,
            origins: offer.origins.clone(),
        })?;
        if action == Action::Move || keys.right {
            unsafe {
                let _ =
                    crate::clipboard::set_effect(data, CFSTR_PERFORMEDDROPEFFECT, DROPEFFECT_NONE);
            }
            return None;
        }
        (action == requested).then_some(action)
    }
}

fn negotiate(
    ptr: *mut DROPEFFECT,
    accept: impl FnOnce(DROPEFFECT) -> Option<Action>,
) -> Result<()> {
    if ptr.is_null() {
        return Err(E_POINTER.into());
    }
    let allowed = unsafe { ptr.replace(DROPEFFECT_NONE) };
    if allowed.0 & (DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK).0 != 0 {
        if let Some(action) = accept(allowed) {
            let result = effect(action);
            if allowed.0 & result.0 != 0 {
                unsafe { ptr.write(result) };
            }
        }
    }
    Ok(())
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        flags: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        if self.offer.take().is_some() {
            (self.callback)(Event::Leave);
        }
        negotiate(effect, |allowed| {
            let offer = Rc::new(Offer::capture(data.as_ref()?, flags, allowed)?);
            let keys = offer.keys(flags, allowed);
            self.offer.replace(Some(offer.clone()));
            self.hover(pt, &offer, keys).map(|(_, action)| action)
        })
    }

    fn DragOver(
        &self,
        flags: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        negotiate(effect, |allowed| {
            let offer = self.offer.borrow().clone()?;
            let keys = offer.keys(flags, allowed);
            self.hover(pt, &offer, keys).map(|(_, action)| action)
        })
    }

    fn DragLeave(&self) -> Result<()> {
        self.offer.take();
        (self.callback)(Event::Leave);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        flags: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let result = negotiate(effect, |allowed| {
            self.deliver(data.as_ref()?, flags, pt, allowed)
        });
        self.DragLeave()?;
        result
    }
}

#[implement(IDropSource)]
struct Source {
    right: bool,
}

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, flags: MODIFIERKEYS_FLAGS) -> HRESULT {
        let (button, opposite) = if self.right {
            (MK_RBUTTON, MK_LBUTTON)
        } else {
            (MK_LBUTTON, MK_RBUTTON)
        };
        if escape.as_bool() || flags.contains(opposite) {
            DRAGDROP_S_CANCEL
        } else if flags.contains(button) {
            S_OK
        } else {
            DRAGDROP_S_DROP
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

unsafe fn outbound_data(paths: &[PathBuf]) -> Result<(IDataObject, DROPEFFECT, Flight)> {
    if paths.is_empty() || paths.iter().any(|path| !path.is_absolute()) {
        return Err(E_INVALIDARG.into());
    }
    let items = crate::file_menu::items(paths)?;
    let mask = SFGAO_CANCOPY | SFGAO_CANMOVE | SFGAO_CANLINK;
    let allowed = DROPEFFECT(items.GetAttributes(SIATTRIBFLAGS_AND, mask)?.0 & mask.0);
    if allowed == DROPEFFECT_NONE {
        return Err(E_INVALIDARG.into());
    }
    let data: IDataObject = items.BindToHandler(None, &BHID_DataObject)?;
    let (data, flight) = outbound::wrap(data);
    Ok((data, allowed, flight))
}

/// # Safety
/// Call on the OLE-initialized thread after releasing mouse capture. DoDragDrop
/// runs a nested message loop, so no UI state borrow may span this call.
pub unsafe fn drag_out(paths: &[PathBuf], right: bool) -> Result<Flight> {
    let (data, allowed, flight) = outbound_data(paths)?;
    let source: IDropSource = Source { right }.into();
    let mut result = DROPEFFECT_NONE;
    DoDragDrop(&data, &source, allowed, &mut result).ok()?;
    Ok(flight)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use windows::Win32::{
        Foundation::TRUE,
        System::{
            Com::STGMEDIUM_0,
            DataExchange::RegisterClipboardFormatW,
            Memory::{GlobalAlloc, GMEM_MOVEABLE},
            Ole::{OleInitialize, OleUninitialize},
        },
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP},
    };

    #[test]
    fn only_an_implicit_move_can_fall_back_to_copy() {
        let keys = Keys::internal(false, false, false, false);
        assert_eq!(keys.action(Action::Copy), Some(Action::Copy));
        assert_eq!(keys.action(Action::Move), Some(Action::Move));
        let restricted = Keys {
            allowed: DROPEFFECT_COPY,
            ..keys
        };
        assert_eq!(restricted.action(Action::Move), Some(Action::Copy));
        assert_eq!(restricted.action(Action::Copy), Some(Action::Copy));
        assert_eq!(restricted.action(Action::Link), None);
        for allowed in [DROPEFFECT_NONE, DROPEFFECT_LINK] {
            assert_eq!(Keys { allowed, ..keys }.action(Action::Move), None);
        }
        let move_only = Keys {
            allowed: DROPEFFECT_MOVE,
            ..keys
        };
        assert_eq!(move_only.action(Action::Copy), None);
        assert_eq!(
            Keys {
                ctrl: true,
                ..move_only
            }
            .action(Action::Move),
            None
        );
        assert_eq!(
            Keys {
                ctrl: true,
                shift: true,
                ..restricted
            }
            .action(Action::Move),
            None
        );
        assert_eq!(
            Keys {
                shift: true,
                ..restricted
            }
            .action(Action::Copy),
            None
        );
        assert_eq!(
            Keys {
                alt: true,
                ..restricted
            }
            .action(Action::Copy),
            None
        );
        assert_eq!(
            Keys {
                right: true,
                ..restricted
            }
            .action(Action::Move),
            Some(Action::Copy)
        );
    }

    #[test]
    fn explorer_can_finish_a_copy_after_drag_returns() {
        use windows::{core::Interface, Win32::UI::Shell::IDataObjectAsyncCapability};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("outbound.txt");
        fs::write(&file, b"source").unwrap();
        unsafe {
            OleInitialize(None).unwrap();
            let (data, allowed, flight) = outbound_data(std::slice::from_ref(&file)).unwrap();
            assert!(!flight.active());
            assert_ne!(allowed & DROPEFFECT_COPY, DROPEFFECT_NONE);
            let target = data.cast::<IDataObjectAsyncCapability>().unwrap();
            assert!(target.GetAsyncMode().unwrap().as_bool());
            target.StartOperation(None).unwrap();
            drop(data);
            assert!(flight.active());
            assert!(target.InOperation().unwrap().as_bool());
            let delayed = target.cast::<IDataObject>().unwrap();
            assert_eq!(
                fs::canonicalize(&paths(&delayed).unwrap()[0]).unwrap(),
                fs::canonicalize(&file).unwrap()
            );
            drop(delayed);
            target.EndOperation(S_OK, None, DROPEFFECT_COPY.0).unwrap();
            assert!(!flight.active());
            assert!(!target.InOperation().unwrap().as_bool());
            drop(target);
            OleUninitialize();
        }
        assert_eq!(fs::read(file).unwrap(), b"source");
    }

    #[test]
    #[ignore = "runs the Windows Shell copy engine on temporary files"]
    fn shell_folder_copies_while_source_dispatches_messages() {
        use windows::{
            core::Interface,
            Win32::UI::{
                Shell::{
                    BHID_SFUIObject, IDataObjectAsyncCapability, IShellItem,
                    SHCreateItemFromParsingName,
                },
                WindowsAndMessaging::*,
            },
        };
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("destination");
        fs::create_dir(&dest).unwrap();
        let file = dir.path().join("source.bin");
        let bytes = vec![0x5a; 16 * 1024 * 1024];
        fs::write(&file, &bytes).unwrap();
        unsafe {
            OleInitialize(None).unwrap();
            {
                let folder: IShellItem =
                    SHCreateItemFromParsingName(&HSTRING::from(dest.as_os_str()), None).unwrap();
                let receiver: IDropTarget = folder.BindToHandler(None, &BHID_SFUIObject).unwrap();
                let (data, _, flight) = outbound_data(std::slice::from_ref(&file)).unwrap();
                let state = data.cast::<IDataObjectAsyncCapability>().unwrap();
                let mut effect = DROPEFFECT_COPY;
                let pt = POINTL::default();
                receiver
                    .DragEnter(&data, MK_LBUTTON | MK_CONTROL, pt, &mut effect)
                    .unwrap();
                assert_eq!(effect, DROPEFFECT_COPY);
                receiver.Drop(&data, MK_CONTROL, pt, &mut effect).unwrap();
                assert!(state.InOperation().unwrap().as_bool());
                assert!(flight.active());
                assert!(
                    !dest.join("source.bin").exists(),
                    "Drop waited for the copy"
                );
                let lifetime = data.downgrade().unwrap();
                drop(state);
                drop(receiver);
                drop(data);
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                let mut msg = MSG::default();
                let mut dispatched = 0;
                while lifetime.upgrade().is_some() || !dest.join("source.bin").exists() {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "count={dispatched} target={:?}",
                        fs::metadata(dest.join("source.bin")).map(|m| m.len())
                    );
                    if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                        dispatched += 1;
                    } else {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
                println!("Messages dispatched during Shell copy: {dispatched}");
                assert!(dispatched > 0);
                assert!(!flight.active());
                assert_eq!(fs::read(dest.join("source.bin")).unwrap(), bytes);
                assert_eq!(fs::read(file).unwrap(), bytes);
            }
            OleUninitialize();
        }
    }

    #[test]
    fn source_cancels_on_escape_and_drops_on_release() {
        for (right, button) in [(true, MK_RBUTTON), (false, MK_LBUTTON)] {
            let source: IDropSource = Source { right }.into();
            unsafe {
                assert_eq!(source.QueryContinueDrag(false, button), S_OK);
                assert_eq!(source.QueryContinueDrag(true, button), DRAGDROP_S_CANCEL);
                assert_eq!(source.QueryContinueDrag(false, MK_CONTROL), DRAGDROP_S_DROP);
                assert_eq!(
                    source.QueryContinueDrag(false, MK_LBUTTON | MK_RBUTTON),
                    DRAGDROP_S_CANCEL
                );
            }
        }
    }

    #[test]
    fn shell_drop_negotiates_at_release_without_asking_the_source_to_delete() {
        let lab = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let lab = if lab.ends_with("transfer-lab") {
            lab
        } else {
            lab.join("target").join("transfer-lab")
        };
        fs::create_dir_all(&lab).unwrap();
        let sample = tempfile::tempdir_in(&lab).unwrap();
        let folder = sample.path();
        let path = folder.join("拖入.txt");
        fs::write(&path, "first").unwrap();
        unsafe {
            OleInitialize(None).unwrap();
            let hwnd = CreateWindowExW(
                Default::default(),
                windows_core::w!("STATIC"),
                windows_core::w!("PomDesk test"),
                WS_POPUP,
                -8000,
                -8000,
                64,
                64,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let delivered = Rc::new(RefCell::new(Vec::new()));
            let events = delivered.clone();
            let slot = register(hwnd, move |event| match event {
                Event::Hover { keys, .. } => keys.action(Action::Move),
                Event::Leave => None,
                Event::Drop { keys, paths, .. } => {
                    let action = keys.action(Action::Move)?;
                    events.borrow_mut().push((action, keys.right, paths));
                    Some(action)
                }
            })
            .unwrap();
            let target = &slot.1;
            let items = crate::file_menu::items(std::slice::from_ref(&path)).unwrap();
            let data: IDataObject = items.BindToHandler(None, &BHID_DataObject).unwrap();
            let p = POINTL { x: -7990, y: -7990 };
            let all = DROPEFFECT_MOVE | DROPEFFECT_COPY | DROPEFFECT_LINK;
            let none = MODIFIERKEYS_FLAGS(0);
            let mut offered = all;
            target
                .DragEnter(&data, MK_LBUTTON, p, &mut offered)
                .unwrap();
            assert_eq!(offered, DROPEFFECT_MOVE);
            offered = all;
            target
                .DragOver(MK_LBUTTON | MK_CONTROL, p, &mut offered)
                .unwrap();
            assert_eq!(offered, DROPEFFECT_COPY);
            offered = all;
            target.Drop(&data, MK_SHIFT, p, &mut offered).unwrap();
            assert_eq!(offered, DROPEFFECT_NONE);
            assert_eq!(
                delivered.borrow()[0],
                (Action::Move, false, vec![path.clone()])
            );
            let fmt = FORMATETC {
                cfFormat: RegisterClipboardFormatW(CFSTR_PERFORMEDDROPEFFECT) as u16,
                ..format()
            };
            let mut medium = data.GetData(&fmt).unwrap();
            let mem = medium.u.hGlobal;
            assert!(GlobalSize(mem) >= size_of::<u32>());
            let ptr = GlobalLock(mem).cast::<u32>();
            assert!(!ptr.is_null());
            assert_eq!(ptr.read_unaligned(), DROPEFFECT_NONE.0);
            let _ = GlobalUnlock(mem);
            ReleaseStgMedium(&mut medium);

            for (button, modifier, expected) in [
                (MK_LBUTTON, MK_CONTROL, DROPEFFECT_COPY),
                (MK_LBUTTON, MODIFIERKEYS_FLAGS(MK_ALT), DROPEFFECT_LINK),
                (MK_RBUTTON, none, DROPEFFECT_NONE),
            ] {
                offered = all;
                target
                    .DragEnter(&data, button | modifier, p, &mut offered)
                    .unwrap();
                offered = all;
                target.Drop(&data, modifier, p, &mut offered).unwrap();
                assert_eq!(offered, expected);
            }
            assert!(delivered.borrow()[3].1);
            offered = all;
            target
                .DragEnter(&data, MK_LBUTTON, p, &mut offered)
                .unwrap();
            target.DragLeave().unwrap();
            offered = all;
            target.Drop(&data, none, p, &mut offered).unwrap();
            assert_eq!(offered, DROPEFFECT_NONE);
            offered = all;
            target
                .DragEnter(&data, MK_LBUTTON, p, &mut offered)
                .unwrap();
            fs::rename(&path, folder.join("original")).unwrap();
            fs::write(&path, "replacement").unwrap();
            offered = all;
            target.Drop(&data, none, p, &mut offered).unwrap();
            assert_eq!(offered, DROPEFFECT_NONE);
            assert_eq!(delivered.borrow().len(), 4);
            drop(data);
            drop(items);
            drop(slot);
            DestroyWindow(hwnd).unwrap();
            OleUninitialize();
        }
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        sample.close().unwrap();
    }

    fn decode(list: &str) -> Option<Vec<PathBuf>> {
        let words: Vec<_> = list.encode_utf16().collect();
        let offset = size_of::<DROPFILES>();
        unsafe {
            let mem = GlobalAlloc(GMEM_MOVEABLE, offset + words.len() * 2).unwrap();
            let ptr = GlobalLock(mem).cast::<u8>();
            assert!(!ptr.is_null());
            ptr.write_bytes(0xff, GlobalSize(mem));
            ptr.cast::<DROPFILES>().write(DROPFILES {
                pFiles: offset as u32,
                fWide: TRUE,
                ..Default::default()
            });
            ptr.add(offset)
                .cast::<u16>()
                .copy_from_nonoverlapping(words.as_ptr(), words.len());
            let _ = GlobalUnlock(mem);
            take_files(
                STGMEDIUM {
                    tymed: TYMED_HGLOBAL.0 as u32,
                    u: STGMEDIUM_0 { hGlobal: mem },
                    ..Default::default()
                },
                10_000,
            )
        }
    }

    #[test]
    fn preserves_order_and_rejects_a_whole_invalid_drop() {
        let long = format!("C:\\{}a.txt", "文件夹\\".repeat(80));
        let other = "D:\\图标.lnk";
        assert_eq!(
            decode(&format!("{long}\0{other}\0\0")),
            Some(vec![PathBuf::from(long), PathBuf::from(other)])
        );
        assert_eq!(decode("C:\\a.txt\0relative.txt\0\0"), None);
        assert_eq!(decode("C:\\missing-terminator.txt\0"), None);
        assert_eq!(decode("\0\0"), None);
    }
}
