use crate::update_files::{assert_local_path, assert_updater, Identity, UPDATER};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Cursor, ErrorKind, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ};
use zip::ZipArchive;

const LIMIT: u64 = 64 * 1024 * 1024;
const CLI: &str = "pomdesk-cli.exe";
const EDITOR: &str = "pomdesk-settings.exe";
const MAIN: &str = "PomDesk.exe";
const LIST: &str = "SHA256SUMS.txt";
pub(super) type Checksums = BTreeMap<String, String>;

pub struct Package {
    pub version: String,
    pub sha256: String,
    pub files: Vec<&'static str>,
    pub hashes: Checksums,
}

pub fn assert_cli(path: &Path, version: &str) -> Result<()> {
    ensure!(
        Identity::read(path).is_ok_and(|info| info.matches(CLI, version)),
        "{} 不是与主程序版本匹配的 PomDesk 命令行工具。",
        path.display()
    );
    Ok(())
}

fn read_bounded(file: File, limit: u64, message: &str) -> Result<Vec<u8>> {
    let size = file.metadata()?.len();
    ensure!(size <= limit, "{message}");
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "{message}");
    Ok(bytes)
}

fn text(bytes: &[u8]) -> Result<String> {
    if let Some(data) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let (chunks, remainder) = data.as_chunks::<2>();
        ensure!(remainder.is_empty(), "无效的 UTF-16 文件。");
        let words = chunks
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>();
        return Ok(String::from_utf16(&words)?);
    }
    Ok(std::str::from_utf8(bytes)?
        .trim_start_matches('\u{feff}')
        .into())
}

fn check_zone(path: &Path) -> Result<()> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let file = match File::open(stream) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let zone = text(&read_bounded(file, 64 * 1024, "来源标记过大。")?)?;
    for (key, value) in zone.lines().filter_map(|line| line.split_once('=')) {
        if key.trim().eq_ignore_ascii_case("ZoneId") && matches!(value.trim(), "3" | "4") {
            bail!("此包带有互联网来源标记。仅支持可信的本地构建。");
        }
    }
    Ok(())
}

fn parse_checksums(s: &str) -> Result<Checksums> {
    let mut hashes = Checksums::new();
    for line in s.lines() {
        let (hash, name) = line.split_once("  ").context("SHA256SUMS.txt 格式错误。")?;
        ensure!(
            !name.is_empty()
                && hash.len() == 64
                && hash.bytes().all(|b| b.is_ascii_hexdigit())
                && hashes
                    .insert(name.to_ascii_lowercase(), hash.to_ascii_uppercase())
                    .is_none(),
            "SHA256SUMS.txt 格式错误或记录重复。"
        );
    }
    Ok(hashes)
}

fn executable(bytes: &[u8]) -> bool {
    let Some(offset) = bytes.get(60..64) else {
        return false;
    };
    let start = u32::from_le_bytes([offset[0], offset[1], offset[2], offset[3]]) as usize;
    bytes.starts_with(b"MZ")
        && bytes
            .get(start..)
            .is_some_and(|data| data.starts_with(b"PE\0\0\x64\x86"))
}

fn digest(data: &[u8]) -> String {
    hex_hash(&Sha256::digest(data))
}

pub(super) fn hex_hash(bytes: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut output = String::with_capacity(64);
    for &byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 15) as usize] as char);
    }
    output
}

fn package_name(name: &str) -> Result<Option<&str>> {
    if name == "PomDesk-Portable-x64.zip" {
        return Ok(None);
    }
    let version = name
        .strip_prefix("PomDesk-v")
        .and_then(|s| s.strip_suffix("-win-x64.zip"))
        .context("请选择 PomDesk-v版本号-win-x64.zip 或 PomDesk-Portable-x64.zip。")?;
    super::version(version)?;
    Ok(Some(version))
}

fn members(count: usize, license: bool) -> Result<Vec<&'static str>> {
    let mut files = match count {
        4 if !license => vec!["试用说明.txt"],
        4 => vec!["LICENSE"],
        5 => vec!["LICENSE", CLI],
        6 => vec!["LICENSE", CLI, UPDATER],
        _ => bail!("更新包文件数量错误。"),
    };
    files.extend(["pomdesk-settings.exe", "NOTICE.txt", MAIN]);
    Ok(files)
}

// The release builder emits short, single-disk archives. Check the original
// count before ZipArchive indexes entries by name (duplicates can disappear).
fn archive_count(data: &[u8]) -> Result<usize> {
    let footer = data.last_chunk::<22>().context("无效的 ZIP 文件。")?;
    ensure!(
        footer.starts_with(b"PK\x05\x06\0\0\0\0")
            && footer[20..] == [0, 0]
            && footer[8..10] == footer[10..12],
        "无效的 ZIP 目录。"
    );
    let count = u16::from_le_bytes([footer[10], footer[11]]) as usize;
    ensure!((4..=6).contains(&count), "更新包文件数量错误。");
    Ok(count)
}

fn unpack(data: &[u8], dir: Option<&Path>, hashes: &mut Checksums) -> Result<Vec<&'static str>> {
    let count = archive_count(data)?;
    let mut archive = ZipArchive::new(Cursor::new(data)).context("无效的文件或 ZIP 目录。")?;
    ensure!(archive.len() == count, "无效的文件：更新包中存在重复项。");
    let files = members(count, archive.file_names().any(|name| name == "LICENSE"))?;
    if let Some(dir) = dir {
        assert_local_path(dir)?;
    }
    for &name in &files {
        let mut entry = archive
            .by_name(name)
            .with_context(|| format!("缺少或无效的文件 {name}。"))?;
        let size = entry.size();
        // unix_mode() alone omits DOS reparse flags. Read the external
        // attributes at offset 38 of the matching central directory record.
        let attr = data
            .get(entry.central_header_start() as usize..)
            .and_then(|record| record.get(38..42))
            .context("无效的 ZIP 属性。")?;
        let attrs = u32::from_le_bytes(attr.try_into()?);
        ensure!(
            entry.name_raw() == name.as_bytes()
                && (1..=LIMIT).contains(&size)
                && attrs & (FILE_ATTRIBUTE_REPARSE_POINT.0 | 0x10) == 0
                && matches!(attrs >> 28, 0 | 8),
            "缺少或无效的文件 {name}。"
        );
        let mut bytes = Vec::with_capacity(size as usize);
        entry.by_ref().take(size + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == size,
            "更新包内容不完整或解压数据超出声明大小。"
        );
        if name.ends_with(".exe") {
            ensure!(executable(&bytes), "更新包不包含 Windows x64 程序。");
            hashes.insert(name.into(), digest(&bytes));
        }
        if let Some(dir) = dir {
            File::create_new(dir.join(name))?.write_all(&bytes)?;
        }
    }
    Ok(files)
}

fn staged_version(dir: &Path, files: &[&str], expected: Option<&str>) -> Result<String> {
    let info = Identity::read(&dir.join(MAIN)).context("主程序版本与更新包不符。")?;
    let version = info
        .field("ProductVersion")
        .context("主程序缺少版本信息。")?;
    ensure!(
        info.matches(MAIN, &version) && expected.is_none_or(|v| v == version),
        "主程序版本与更新包不符。"
    );
    if files.contains(&CLI) {
        assert_cli(&dir.join(CLI), &version)?;
    }
    if files.contains(&UPDATER) {
        assert_updater(&dir.join(UPDATER), &version)?;
        ensure!(
            Identity::read(&dir.join(EDITOR)).is_ok_and(|i| i.matches(EDITOR, &version)),
            "设置中心版本与主程序不符。"
        );
    }
    Ok(version)
}

pub fn assert_installed(dir: &Path, version: &str) -> Result<()> {
    for name in [MAIN, EDITOR, CLI, UPDATER] {
        assert_local_path(&dir.join(name))?;
    }
    staged_version(dir, &[MAIN, CLI, UPDATER], Some(version))?;
    Ok(())
}

fn inspect(
    path: &Path,
    current: &str,
    stage: Option<(&Path, &str)>,
    publisher: Option<&Path>,
) -> Result<Package> {
    assert_local_path(path)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("无效的更新包名称。")?;
    let declared = package_name(name)?;
    if let Some(version) = declared {
        ensure!(
            super::newer(version, current)?,
            "更新包的版本必须高于当前版本。"
        );
    }
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)?;
    if publisher.is_none() {
        check_zone(path)?;
    }
    let list = path.with_file_name(LIST);
    let expected = if publisher.is_some() && !list.try_exists()? {
        None
    } else {
        ensure!(list.is_file(), "请把 SHA256SUMS.txt 放到更新包所在目录。");
        assert_local_path(&list)?;
        let bytes = read_bounded(File::open(&list)?, 16 * 1024, "校验文件过大。")?;
        Some(parse_checksums(&text(&bytes)?)?)
    };
    let data = read_bounded(file, LIMIT, "更新包过大。")?;
    let sha256 = digest(&data);
    if let Some(expected) = &expected {
        ensure!(
            expected.get(&name.to_ascii_lowercase()) == Some(&sha256),
            "更新包的 SHA-256 与清单不符。"
        );
    }
    if let Some((_, pin)) = stage {
        ensure!(pin.eq_ignore_ascii_case(&sha256), "确认后更新包发生变化。");
    }
    let temp;
    let dir = match stage {
        Some((dir, _)) => dir,
        None => {
            temp = tempfile::tempdir()?;
            temp.path()
        }
    };
    let mut hashes = Checksums::new();
    let files = unpack(&data, Some(dir), &mut hashes)?;
    if let Some(expected) = &expected {
        for (file, hash) in &hashes {
            ensure!(
                expected.get(&file.to_ascii_lowercase()) == Some(hash),
                "{file} 的 SHA-256 与清单不符。"
            );
        }
    }
    let version = staged_version(dir, &files, declared)?;
    ensure!(
        super::newer(&version, current)?,
        "更新包的版本必须高于当前版本。"
    );
    if let Some(publisher) = publisher {
        for file in hashes.keys() {
            super::signature::verify(&dir.join(file), publisher)?;
        }
        if expected.is_none() {
            let mut output = File::create_new(list)?;
            for (file, hash) in &hashes {
                writeln!(output, "{hash}  {file}")?;
            }
            writeln!(output, "{sha256}  {name}")?;
        }
    }
    Ok(Package {
        version,
        sha256,
        files,
        hashes,
    })
}

// Recheck the actual images after waiting for the old host to release them.
pub fn verify_staged(dir: &Path, hashes: &Checksums) -> Result<()> {
    for (name, expected) in hashes {
        let path = dir.join(name);
        assert_local_path(&path)?;
        let bytes = read_bounded(File::open(path)?, LIMIT, "程序文件过大。")?;
        ensure!(
            digest(&bytes) == *expected,
            "等待退出期间 {name} 发生变化。"
        );
    }
    Ok(())
}

pub fn read_package(zip: &Path, current: &str, stage: Option<(&Path, &str)>) -> Result<Package> {
    inspect(zip, current, stage, None)
}

pub fn verify_signed_payload(zip: &Path, current: &str, publisher: &Path) -> Result<Package> {
    inspect(zip, current, None, Some(publisher))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{write::SimpleFileOptions, ZipWriter};

    fn fixture(count: usize) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let mut fake = [0u8; 70];
        fake[..2].copy_from_slice(b"MZ");
        fake[60] = 64;
        fake[64..].copy_from_slice(b"PE\0\0\x64\x86");
        for name in members(count, true)? {
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(&fake)?;
        }
        Ok(zip.finish()?.into_inner())
    }

    #[test]
    fn legacy_and_complete_archives_reject_windows_and_unix_links() -> Result<()> {
        for count in 4..=6 {
            let mut bytes = fixture(count)?;
            let files = unpack(&bytes, None, &mut Checksums::new())?;
            assert_eq!(files.len(), count);
            let start = ZipArchive::new(Cursor::new(&bytes))?
                .by_name(MAIN)?
                .central_header_start() as usize;
            for attrs in [0x400_u32, 0xa0000000] {
                bytes[start + 38..start + 42].copy_from_slice(&attrs.to_le_bytes());
                assert!(unpack(&bytes, None, &mut Checksums::new()).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn changed_staged_executable_is_rejected() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut hashes = Checksums::new();
        unpack(&fixture(6)?, Some(temp.path()), &mut hashes)?;
        verify_staged(temp.path(), &hashes)?;
        std::fs::write(temp.path().join(UPDATER), b"changed")?;
        assert!(verify_staged(temp.path(), &hashes).is_err());
        Ok(())
    }

    #[test]
    fn checksums_reject_ambiguous_names() {
        let hash = digest(b"abc");
        assert_eq!(
            hash,
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
        assert!(parse_checksums(&format!("{hash}  PomDesk.exe\n{hash}  pomdesk.exe")).is_err());
    }
}
