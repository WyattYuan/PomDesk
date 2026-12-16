//! File and product checks shared by the host and the updater.
use anyhow::{bail, ensure, Context, Result};
use std::{
    os::windows::fs::MetadataExt,
    path::{Component, Path, Prefix},
};
use windows::{
    core::HSTRING,
    Win32::Storage::FileSystem::{
        GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
        FILE_ATTRIBUTE_REPARSE_POINT,
    },
};

pub const UPDATER: &str = "pomdesk-updater.exe";

pub fn assert_local_path(path: &Path) -> Result<()> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        bail!("请选择本机磁盘上的文件。");
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        bail!("请选择本机磁盘上的文件。");
    };
    let root = HSTRING::from(format!(r"{}:\", letter as char));
    ensure!(
        parts.next() == Some(Component::RootDir)
            && parts.all(|part| matches!(part, Component::Normal(name)
                if !name.as_encoded_bytes().contains(&b':')))
            // DRIVE_REMOVABLE or DRIVE_FIXED.
            && matches!(unsafe { GetDriveTypeW(&root) }, 2 | 3),
        "请选择本机磁盘上的文件。"
    );
    // Check ancestors first so a junction cannot redirect the next lookup.
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let metadata = part
            .symlink_metadata()
            .with_context(|| format!("无法检查路径 {}", part.display()))?;
        ensure!(
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
            "更新路径不能经过链接或重解析点。"
        );
    }
    Ok(())
}

pub struct Identity(Vec<u32>);

impl Identity {
    pub fn read(path: &Path) -> Result<Self> {
        let path = HSTRING::from(path.as_os_str());
        let size = unsafe { GetFileVersionInfoSizeW(&path, None) };
        ensure!((1..=1024 * 1024).contains(&size), "程序版本资源无效。");
        let mut words = vec![0; (size as usize).div_ceil(4)];
        unsafe { GetFileVersionInfoW(&path, None, size, words.as_mut_ptr().cast())? };
        Ok(Self(words))
    }

    pub fn field(&self, name: &str) -> Option<String> {
        let key = HSTRING::from(format!(r"\StringFileInfo\040904b0\{name}"));
        let mut value = std::ptr::null_mut();
        let mut length = 0;
        let base = self.0.as_ptr();
        if !unsafe { VerQueryValueW(base.cast(), &key, &mut value, &mut length) }.as_bool() {
            return None;
        }
        let offset = value.addr().checked_sub(base.addr())?;
        let available = std::mem::size_of_val(self.0.as_slice()).checked_sub(offset)?;
        if !offset.is_multiple_of(2) || length as usize > available / 2 {
            return None;
        }
        // Reconstruct the slice from our aligned allocation, after checking the returned range.
        let text = unsafe {
            std::slice::from_raw_parts(base.cast::<u16>().add(offset / 2), length as usize)
        };
        String::from_utf16(text.strip_suffix(&[0])?).ok()
    }

    pub fn matches(&self, file: &str, version: &str) -> bool {
        self.field("ProductName").as_deref() == Some("PomDesk")
            && self.field("OriginalFilename").as_deref() == Some(file)
            && self.field("ProductVersion").as_deref() == Some(version)
    }
}

pub fn assert_updater(path: &Path, version: &str) -> Result<()> {
    ensure!(
        Identity::read(path).is_ok_and(|info| info.matches(UPDATER, version)),
        "{} 不是与主程序版本匹配的 PomDesk 更新器。",
        path.display()
    );
    Ok(())
}
