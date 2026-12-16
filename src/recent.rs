use crate::model::lexical_path_key;
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read},
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows::{
    core::{Interface, HSTRING},
    Win32::{
        Foundation::{GENERIC_READ, HANDLE, RPC_E_CHANGED_MODE},
        Storage::FileSystem::{
            FileDispositionInfo, GetDriveTypeW, SetFileInformationByHandle, DELETE,
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistStream,
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
            },
            WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
        },
        UI::Shell::{IShellLinkW, SHCreateMemStream, ShellLink, SLGP_RAWPATH},
    },
};

struct Apartment(bool);

impl Apartment {
    fn enter() -> io::Result<Self> {
        let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if init != RPC_E_CHANGED_MODE {
            init.ok()?;
        }
        Ok(Self(init.is_ok()))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

fn local(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    if lexical_path_key(path).is_none() {
        return false;
    }
    let root = HSTRING::from(format!(r"{}:\", letter as char));
    if !matches!(
        unsafe { GetDriveTypeW(&root) },
        DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK
    ) {
        return false;
    }
    // Test each ancestor before looking through it. A junction on a local
    // drive can redirect the rest of the path to an unavailable share.
    let mut part = PathBuf::new();
    for component in path.components() {
        part.push(component);
        if let Component::Normal(name) = component {
            if name.as_encoded_bytes().contains(&b':')
                || !part.symlink_metadata().is_ok_and(|m| {
                    m.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE).0
                        == 0
                })
            {
                return false;
            }
        }
    }
    true
}

fn shortcut(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
}

fn target(file: &File) -> io::Result<PathBuf> {
    const MAX: u64 = 16 * 1024 * 1024;
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "最近使用记录无效。");
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || metadata.len() > MAX
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(MAX + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX {
        return Err(invalid());
    }
    let mut name = vec![0u16; 32_768];
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let stream = SHCreateMemStream(Some(&bytes)).ok_or_else(invalid)?;
        link.cast::<IPersistStream>()?.Load(&stream)?;
        // Resolve may search remote volumes and update the original link.
        link.GetPath(&mut name, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
    }
    let end = name.iter().position(|&ch| ch == 0).ok_or_else(invalid)?;
    let path = PathBuf::from(OsString::from_wide(&name[..end]));
    if !local(&path) {
        return Err(invalid());
    }
    Ok(path)
}

pub fn resolve(path: &Path) -> Option<PathBuf> {
    if !shortcut(path) || !local(path) {
        return None;
    }
    let _com = Apartment::enter().ok()?;
    target(&File::open(path).ok()?).ok()
}

pub fn list(folder: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    if !local(folder) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "最近使用目录不可用。",
        ));
    }
    let _com = Apartment::enter()?;
    let mut records = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if !shortcut(&path) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_file()
            && metadata.file_attributes()
                & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE).0
                == 0
        {
            records.push((std::cmp::Reverse(metadata.last_write_time()), path));
        }
    }
    records.sort_unstable();
    let mut seen = HashSet::new();
    Ok(records
        .into_iter()
        .filter_map(|(_, entry)| {
            let target = target(&File::open(&entry).ok()?).ok()?;
            (target.is_file() && seen.insert(lexical_path_key(&target)?)).then_some((target, entry))
        })
        .collect())
}

pub fn remove(folder: &Path, entry: &Path) -> io::Result<()> {
    if entry.parent() != Some(folder) || !shortcut(entry) || !local(entry) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "只能移除最近使用目录中的快捷方式。",
        ));
    }
    let _com = Apartment::enter()?;
    let file = File::options()
        .access_mode(GENERIC_READ.0 | DELETE.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(entry)?;
    target(&file)?;
    // Delete through the same handle whose contents we verified.
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            std::mem::size_of_val(&info) as u32,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::IPersistFile;

    fn link(source: &Path, destination: &Path) {
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(source)).unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Save(&HSTRING::from(destination), true)
                .unwrap();
        }
    }

    #[test]
    fn only_the_chosen_record_is_removed_and_its_target_survives() {
        let _com = Apartment::enter().unwrap();
        let root = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("test-recent-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let recent = root.join("最近使用");
        fs::create_dir(&recent).unwrap();
        let source = root.join("原件.txt");
        fs::write(&source, b"unchanged").unwrap();
        let other = root.join("图像.png");
        fs::write(&other, b"picture").unwrap();
        let folder = recent.join("目录.lnk");
        link(&root, &folder);
        assert_eq!(resolve(&folder), Some(root.clone()));
        for (folder_shortcuts, expected) in [(false, "快捷方式"), (true, "目录")] {
            let rules = crate::preferences::Rules {
                folder_shortcuts,
                ..Default::default()
            };
            let scan = crate::rules::Watch::default()
                .scan(&recent, &rules, crate::rules::Mode::Manual)
                .unwrap();
            assert_eq!(scan.matches, [(folder.clone(), expected.to_owned())]);
        }
        let old = recent.join("旧记录.lnk");
        let newer = recent.join("新记录.LNK");
        let duplicate = recent.join("旧副本.lnk");
        let wrong = recent.join("无效.lnk");
        let outside = root.join("外部.lnk");
        fs::write(&wrong, b"not a link").unwrap();
        link(&source, &newer);
        link(&source, &duplicate);
        link(&source, &outside);
        link(&other, &old);
        for file in [&old, &duplicate] {
            File::options()
                .write(true)
                .open(file)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH)
                .unwrap();
        }
        assert_eq!(
            list(&recent).unwrap(),
            [
                (source.clone(), newer.clone()),
                (other.clone(), old.clone())
            ]
        );
        for path in [&wrong, &outside, &source] {
            assert!(remove(&recent, path).is_err());
            assert!(path.exists());
        }
        remove(&recent, &newer).unwrap();
        assert!(!newer.exists());
        assert!(duplicate.exists() && old.exists());
        assert_eq!(fs::read(source).unwrap(), b"unchanged");
        assert_eq!(fs::read(other).unwrap(), b"picture");
        fs::remove_dir_all(root).unwrap();
    }
}
