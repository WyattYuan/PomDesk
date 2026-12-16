use std::{
    ffi::{c_void, OsString},
    fs::File,
    io,
    mem::{offset_of, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use serde::{Deserialize, Serialize};
use windows::Win32::{
    Foundation::{ERROR_HANDLE_EOF, HANDLE, RPC_E_CHANGED_MODE},
    Storage::FileSystem::*,
    System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistStream,
        StructuredStorage::CreateStreamOnHGlobal, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
        STREAM_SEEK_SET,
    },
    System::SystemServices::FILE_NAMED_STREAMS,
    UI::Shell::{IShellLinkW, ShellLink},
};
use windows_core::{Interface, HSTRING};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Identity {
    pub volume: u64,
    id: [u8; 16],
}

impl Identity {
    pub fn text(&self) -> String {
        format!("{:016x}-{:032x}", self.volume, u128::from_be_bytes(self.id))
    }
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

pub(crate) fn identity(file: &File) -> io::Result<Identity> {
    let mut info = FILE_ID_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )?;
    }
    if info.FileId.Identifier == [0; 16] {
        return Err(io::Error::other("无法核实文件身份"));
    }
    // NTFS name tunnelling can change the creation time during publication.
    Ok(Identity {
        volume: info.VolumeSerialNumber,
        id: info.FileId.Identifier,
    })
}

// Exclude deletion on every ancestor until the operation ends. Open the leaf
// itself, even if another process replaced it with a junction during enumeration.
pub(super) fn open(path: &Path, attributes_only: bool, delete: bool) -> io::Result<File> {
    let (access, share) = if attributes_only {
        (FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE)
    } else {
        (FILE_GENERIC_READ, FILE_SHARE_READ)
    };
    let file = File::options()
        .access_mode(if delete {
            access.0 | DELETE.0
        } else {
            access.0
        })
        .share_mode(share.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::other("路径包含重解析点，已停止操作"));
    }
    Ok(file)
}

// The final name is claimed by the kernel without ReplaceIfExists, against
// exactly the file handle whose identity we verified.
pub(super) fn publish(file: &File, path: &Path) -> io::Result<()> {
    let path: Vec<u16> = path.as_os_str().encode_wide().collect();
    let bytes = size_of::<FILE_RENAME_INFO>() + path.len() * 2;
    let mut buf = vec![0u64; bytes.div_ceil(8)];
    let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // The variable-sized FILE_RENAME_INFO is aligned to 8 on x64. The zero
    // prefix sets both ReplaceIfExists and RootDirectory to zero.
    unsafe {
        (*info).FileNameLength = (path.len() * 2) as u32;
        let name = info
            .cast::<u8>()
            .add(offset_of!(FILE_RENAME_INFO, FileName));
        std::ptr::copy_nonoverlapping(path.as_ptr(), name.cast(), path.len());
        SetFileInformationByHandle(handle(file), FileRenameInfo, info.cast(), bytes as u32)?;
    }
    Ok(())
}

pub(super) fn remove(file: File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            handle(&file),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )?;
    }
    Ok(())
}

pub(super) fn streams(path: &Path, file: &File) -> io::Result<Vec<OsString>> {
    let mut data = WIN32_FIND_STREAM_DATA::default();
    let out = (&raw mut data).cast();
    let mut names = Vec::new();
    unsafe {
        let handle = match FindFirstStreamW(&HSTRING::from(path), FindStreamInfoStandard, out, None)
        {
            Err(e) if e.code() == ERROR_HANDLE_EOF.to_hresult() => return Ok(names),
            Err(e) => {
                let mut flags = 0;
                GetVolumeInformationByHandleW(
                    handle(file),
                    None,
                    None,
                    None,
                    Some(&mut flags),
                    None,
                )?;
                if flags & FILE_NAMED_STREAMS == 0 {
                    return Ok(names);
                }
                return Err(e.into());
            }
            Ok(handle) => handle,
        };
        loop {
            let len = data.cStreamName.iter().take_while(|c| **c != 0).count();
            let name = OsString::from_wide(&data.cStreamName[..len]);
            if name != "::$DATA" {
                names.push(name);
            }
            if let Err(e) = FindNextStreamW(handle, out) {
                FindClose(handle)?;
                if e.code() != ERROR_HANDLE_EOF.to_hresult() {
                    return Err(e.into());
                }
                break;
            }
        }
    }
    names.sort();
    Ok(names)
}

pub(super) fn open_stream(path: &Path) -> io::Result<File> {
    // DELETE is already held on the base file when moving or undoing a copy.
    File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
}

pub(super) fn flush(path: &Path) -> io::Result<()> {
    File::options()
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?
        .sync_all()
}

unsafe extern "system" fn copy_progress(
    _: i64,
    _: i64,
    _: i64,
    _: i64,
    _: u32,
    _: LPPROGRESS_ROUTINE_CALLBACK_REASON,
    _: HANDLE,
    _: HANDLE,
    data: *const c_void,
) -> COPYPROGRESSROUTINE_PROGRESS {
    // CopyFileExW is synchronous. The caller keeps this flag alive throughout.
    if unsafe { &*data.cast::<AtomicBool>() }.load(Ordering::Relaxed) {
        PROGRESS_CANCEL
    } else {
        PROGRESS_CONTINUE
    }
}

pub(super) fn copy(source: &Path, target: &Path, cancel: &AtomicBool) -> io::Result<()> {
    unsafe {
        CopyFileExW(
            &HSTRING::from(source),
            &HSTRING::from(target),
            Some(copy_progress),
            Some(std::ptr::from_ref(cancel).cast()),
            None,
            COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_COPY_SYMLINK,
        )?;
    }
    Ok(())
}

// IPersistFile::Save can overwrite a concurrent file. Serialize to memory
// instead so the caller can always use CREATE_NEW.
pub(super) fn shortcut(source: &Path) -> io::Result<Vec<u8>> {
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if init != RPC_E_CHANGED_MODE {
            init.ok()?;
        }
        let result = serialize_link(source);
        if init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

unsafe fn serialize_link(source: &Path) -> io::Result<Vec<u8>> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
    link.SetPath(&HSTRING::from(source))?;
    if let Some(parent) = source.parent() {
        link.SetWorkingDirectory(&HSTRING::from(parent))?;
    }
    let stream = CreateStreamOnHGlobal(Default::default(), true)?;
    link.cast::<IPersistStream>()?.Save(&stream, true)?;
    let mut size = 0;
    stream.Seek(
        0,
        windows::Win32::System::Com::STREAM_SEEK_END,
        Some(&mut size),
    )?;
    if size == 0 || size > 16 * 1024 * 1024 {
        return Err(io::Error::other("快捷方式大小异常"));
    }
    stream.Seek(0, STREAM_SEEK_SET, None)?;
    let mut bytes = vec![0; size as usize];
    let mut read = 0;
    stream
        .Read(bytes.as_mut_ptr().cast(), size as u32, Some(&mut read))
        .ok()?;
    if read != size as u32 {
        return Err(io::Error::other("快捷方式不完整"));
    }
    Ok(bytes)
}
