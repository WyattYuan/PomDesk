use std::{cell::RefCell, mem, os::windows::ffi::OsStrExt, path::PathBuf};
use windows::{
    core::{Error, Interface, Owned, Result, HRESULT, PCWSTR},
    Win32::{
        Foundation::{E_INVALIDARG, HANDLE, HGLOBAL, HWND, S_OK},
        System::{
            Com::{
                IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
            },
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
                RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
            Ole::{
                OleFlushClipboard, OleGetClipboard, OleSetClipboard, ReleaseStgMedium,
                CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE,
            },
        },
        UI::Shell::{
            BHID_DataObject, CFSTR_PASTESUCCEEDED, CFSTR_PERFORMEDDROPEFFECT,
            CFSTR_PREFERREDDROPEFFECT,
        },
    },
};

use crate::transfer::Origins;
use std::collections::HashSet;

// An external IDataObject can keep returning paths that a previous paste
// already moved. A retry may operate only on the original, remaining files.
struct PendingCut {
    sequence: u32,
    origins: Origins,
    delivered: HashSet<PathBuf>,
}
impl PendingCut {
    fn remaining(&self, paths: &mut Vec<PathBuf>) -> std::io::Result<Origins> {
        paths.retain(|path| !self.delivered.contains(path));
        self.origins.verify(paths)?;
        Ok(self.origins.clone())
    }
}

struct ClipboardFiles {
    data: IDataObject,
    sequence: u32,
    cut: Option<Origins>,
}
thread_local! {
    static PENDING: RefCell<Option<PendingCut>> = const {RefCell::new(None)};
    static OWNED: RefCell<Option<ClipboardFiles>> = const { RefCell::new(None) };
}
// The generated binding maps both S_OK and S_FALSE to Ok(()).
windows::core::link!("ole32.dll" "system" fn OleIsCurrentClipboard(data: *mut core::ffi::c_void) -> HRESULT);

unsafe fn allocate(bytes: &[u8]) -> Result<Owned<HGLOBAL>> {
    let memory = Owned::new(GlobalAlloc(GMEM_MOVEABLE, bytes.len())?);
    let ptr = GlobalLock(*memory).cast::<u8>();
    if ptr.is_null() {
        return Err(Error::from_thread());
    }
    // The new allocation is locked and has room for exactly this slice.
    ptr.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
    let _ = GlobalUnlock(*memory);
    Ok(memory)
}

unsafe fn format(name: PCWSTR) -> Result<FORMATETC> {
    let id = RegisterClipboardFormatW(name);
    if id == 0 {
        return Err(Error::from_thread());
    }
    Ok(FORMATETC {
        cfFormat: id as u16,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    })
}

/// # Safety
/// Use a live object in this OLE apartment and a terminated Shell format name.
pub(crate) unsafe fn set_effect(
    data: &IDataObject,
    name: PCWSTR,
    effect: DROPEFFECT,
) -> Result<()> {
    let memory = allocate(&effect.0.to_le_bytes())?;
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: *memory },
        ..Default::default()
    };
    data.SetData(&format(name)?, &medium, true)?;
    mem::forget(memory); // SetData accepted ownership.
    Ok(())
}

unsafe fn is_cut(data: &IDataObject) -> bool {
    let Ok(fmt) = format(CFSTR_PREFERREDDROPEFFECT) else {
        return false;
    };
    let Ok(mut medium) = data.GetData(&fmt) else {
        return false;
    };
    let mut cut = false;
    if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        let memory = medium.u.hGlobal;
        if GlobalSize(memory) >= size_of::<u32>() {
            let ptr = GlobalLock(memory).cast::<u32>();
            if !ptr.is_null() {
                cut = ptr.read_unaligned() == DROPEFFECT_MOVE.0;
                let _ = GlobalUnlock(memory);
            }
        }
    }
    ReleaseStgMedium(&mut medium);
    cut
}

unsafe fn file_data(paths: &[PathBuf], cut: bool) -> Result<IDataObject> {
    if paths.is_empty() || paths.iter().any(|path| !path.is_absolute()) {
        return Err(E_INVALIDARG.into());
    }
    let data = crate::file_menu::items(paths)?.BindToHandler(None, &BHID_DataObject)?;
    let effect = if cut {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };
    set_effect(&data, CFSTR_PREFERREDDROPEFFECT, effect)?;
    Ok(data)
}

/// # Safety
/// Call on the OLE-initialized UI thread, and flush before uninitializing OLE.
pub unsafe fn copy(paths: &[PathBuf], cut: Option<Origins>) -> Result<()> {
    let data = file_data(paths, cut.is_some())?;
    // Preparing Shell formats can take time. Bind a cut to the selection
    // the user made, never to a new snapshot of a later namesake.
    if let Some(origins) = &cut {
        origins
            .verify(paths)
            .map_err(|e| Error::new(E_INVALIDARG, e.to_string()))?;
    }
    OleSetClipboard(&data)?;
    OWNED.replace(Some(ClipboardFiles {
        data,
        sequence: GetClipboardSequenceNumber(),
        cut,
    }));
    Ok(())
}

fn path_text(paths: &[PathBuf]) -> Result<Vec<u8>> {
    if paths.is_empty() || paths.iter().any(|path| !path.is_absolute()) {
        return Err(E_INVALIDARG.into());
    }
    let mut bytes = Vec::new();
    for path in paths {
        if !bytes.is_empty() {
            bytes.extend_from_slice(b"\r\0\n\0");
        }
        bytes.extend(path.as_os_str().encode_wide().flat_map(u16::to_le_bytes));
    }
    bytes.extend([0, 0]);
    Ok(bytes)
}

/// # Safety
/// The owner must be a live window on this thread.
pub unsafe fn copy_paths(owner: HWND, paths: &[PathBuf]) -> Result<()> {
    if owner.is_invalid() {
        return Err(E_INVALIDARG.into());
    }
    let memory = allocate(&path_text(paths)?)?;
    OpenClipboard(Some(owner))?;
    let result = EmptyClipboard()
        .and_then(|()| SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(memory.0))));
    let _ = CloseClipboard();
    result?;
    mem::forget(memory); // The clipboard now owns this text.
    OWNED.take();
    Ok(())
}

/// # Safety
/// Call on the OLE-initialized UI thread.
pub unsafe fn read() -> Option<(Vec<PathBuf>, bool)> {
    let data = OleGetClipboard().ok()?;
    let mut paths = crate::ole::paths(&data)?;
    let cut = is_cut(&data);
    let sequence = GetClipboardSequenceNumber();
    PENDING.with_borrow_mut(|value| {
        if let Some(pending) = value {
            if cut && pending.sequence == sequence {
                paths.retain(|path| !pending.delivered.contains(path));
            } else {
                *value = None;
            }
        }
    });
    Some((paths, cut))
}

pub unsafe fn cut_origins(sequence: u32, paths: &mut Vec<PathBuf>) -> std::io::Result<Origins> {
    if sequence == 0 || sequence != GetClipboardSequenceNumber() {
        return Err(std::io::Error::other("剪贴板已更换，请重新剪切。"));
    }
    if let Some(prior) = PENDING.with_borrow(|v| {
        v.as_ref()
            .filter(|c| c.sequence == sequence)
            .map(|pending| pending.remaining(paths))
    }) {
        return prior;
    }
    let local = OWNED.with_borrow(|v| {
        v.as_ref().and_then(|v| {
            v.cut
                .as_ref()
                .map(|ids| (v.sequence, v.data.clone(), ids.clone()))
        })
    });
    let origins = match local {
        Some((stored, data, origins))
            if stored == sequence || OleIsCurrentClipboard(data.as_raw()) == S_OK =>
        {
            origins.verify(paths)?;
            origins
        }
        _ => Origins::capture(paths)?,
    };
    PENDING.replace(Some(PendingCut {
        sequence,
        origins: origins.clone(),
        delivered: HashSet::new(),
    }));
    Ok(origins)
}

pub fn delivered(sequence: u32, paths: impl Iterator<Item = PathBuf>) {
    PENDING.with_borrow_mut(|current| {
        if let Some(cut) = current.as_mut().filter(|v| v.sequence == sequence) {
            cut.delivered.extend(paths);
        }
    });
}

/// # Safety
/// Call only after moving every cut file, using the sequence captured before pasting.
pub unsafe fn consumed(sequence: u32) {
    if sequence == 0 || GetClipboardSequenceNumber() != sequence {
        return;
    }
    let Ok(data) = OleGetClipboard() else { return };
    if !is_cut(&data) || GetClipboardSequenceNumber() != sequence {
        return;
    }
    // We already moved the files. The source must not delete them a second time.
    let _ = set_effect(&data, CFSTR_PERFORMEDDROPEFFECT, DROPEFFECT_NONE);
    let _ = set_effect(&data, CFSTR_PASTESUCCEEDED, DROPEFFECT_MOVE);
    if OpenClipboard(None).is_ok() {
        if GetClipboardSequenceNumber() == sequence {
            let _ = EmptyClipboard();
        }
        let _ = CloseClipboard();
    }
}

/// # Safety
/// Call on the same UI thread as copy, before OleUninitialize.
pub unsafe fn flush() {
    if let Some(ClipboardFiles { data, .. }) = OWNED.take() {
        if OleIsCurrentClipboard(data.as_raw()) == S_OK {
            let _ = OleFlushClipboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};

    #[test]
    fn shell_data_round_trips_without_touching_the_clipboard() {
        // SAFETY: both the shell object and its media stay on this OLE thread.
        unsafe {
            OleInitialize(None).unwrap();
            let exe = std::env::current_exe().unwrap();
            let paths = [exe.clone(), exe.parent().unwrap().to_owned()];
            for cut in [false, true] {
                let data = file_data(&paths, cut).unwrap();
                assert_eq!(crate::ole::paths(&data).unwrap(), paths);
                assert_eq!(is_cut(&data), cut);
            }
            OleUninitialize();
        }
    }

    #[test]
    fn retry_cut_ignores_delivered_names_and_rejects_a_replaced_remainder() {
        let sample = tempfile::tempdir().unwrap();
        let temp = sample.path();
        let a = temp.join("first.txt");
        let b = temp.join("second.txt");
        let original = vec![a.clone(), b.clone()];
        for path in &original {
            std::fs::write(path, b"v1").unwrap();
        }
        let cut = PendingCut {
            sequence: 1,
            origins: Origins::capture(&original).unwrap(),
            delivered: HashSet::from([a.clone()]),
        };
        std::fs::rename(&a, temp.join("moved")).unwrap();
        std::fs::write(&a, b"v2").unwrap();
        let mut paths = original.clone();
        cut.remaining(&mut paths).unwrap();
        assert_eq!(&paths[..], std::slice::from_ref(&b));
        std::fs::rename(&b, temp.join("other")).unwrap();
        std::fs::write(&b, b"v2").unwrap();
        assert!(cut.remaining(&mut original.clone()).is_err());
        sample.close().unwrap();
    }

    #[test]
    fn paths_are_plain_unicode_lines() {
        let paths = [
            PathBuf::from(r"C:\文件 名.txt"),
            PathBuf::from(r"D:\图标.lnk"),
        ];
        let expected = "C:\\文件 名.txt\r\nD:\\图标.lnk\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(path_text(&paths).unwrap(), expected);
        assert!(path_text(&[]).is_err());
    }
}
