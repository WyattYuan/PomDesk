use super::{check_cancel, win, win::Identity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    sync::atomic::AtomicBool,
};

fn valid_name(name: &OsStr) -> bool {
    let Some(text) = name.to_str() else {
        return false;
    };
    let stem = text
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !text.ends_with([' ', '.'])
        && !text.contains([':', '\0'])
        && !matches!(
            stem.as_str(),
            "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        })
}

pub(super) fn validate(path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(
            p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _)
        ))
        || path.components().any(|c| match c {
            Component::Normal(name) => !valid_name(name),
            Component::ParentDir | Component::CurDir => true,
            _ => false,
        })
    {
        return Err(io::Error::other("需要有效的绝对文件路径"));
    }
    Ok(())
}

pub(super) fn parent(path: &Path) -> io::Result<&Path> {
    path.parent()
        .ok_or_else(|| io::Error::other("不能操作卷根目录"))
}

pub(super) fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub(crate) struct Directory(Vec<(Identity, File)>);

impl Directory {
    pub fn lock(path: &Path, create: bool) -> io::Result<Self> {
        validate(path)?;
        let mut chain = Vec::new();
        for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if create && !exists(dir)? {
                fs::create_dir(dir)?;
            }
            let file = win::open(dir, true, false)?;
            if !file.metadata()?.is_dir() {
                return Err(io::Error::other("目标目录不可用"));
            }
            chain.push((win::identity(&file)?, file));
        }
        Ok(Self(chain))
    }

    pub fn id(&self) -> Identity {
        self.0.last().unwrap().0
    }

    pub fn contains(&self, id: Identity) -> bool {
        self.0.iter().any(|(actual, _)| *actual == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stamp {
    pub id: Identity,
    members: [u8; 32],
    pub contents: [u8; 32],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    Rename,
    Remove,
}

struct Entry {
    path: PathBuf,
    file: File,
    directory: bool,
    modified: u64,
    names: Vec<OsString>,
}

// Entries are held in preorder. No path is reopened for deletion, and a new
// child in a directory makes removal fail instead of being recursively erased.
pub(super) struct Tree {
    pub stamp: Stamp,
    entries: Vec<Entry>,
    streams: Vec<File>,
}

fn hash_name(hash: &mut Sha256, name: &OsStr) {
    hash.update((name.len() as u64).to_le_bytes());
    hash.update(name.as_encoded_bytes());
}

fn hash_data(
    hash: &mut Sha256,
    mut file: &File,
    buffer: &mut [u8],
    cancel: &AtomicBool,
) -> io::Result<()> {
    let size = file.metadata()?.len();
    hash.update(size.to_le_bytes());
    let mut read = 0;
    loop {
        check_cancel(cancel)?;
        let count = file.read(buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        read += count as u64;
    }
    if read != size {
        return Err(io::Error::other("读取时文件大小发生变化"));
    }
    Ok(())
}

impl Tree {
    pub fn read(root: &Path, access: Access, cancel: &AtomicBool) -> io::Result<Self> {
        validate(root)?;
        let mut pending = vec![root.to_owned()];
        let mut entries = Vec::new();
        let mut streams = Vec::new();
        let mut members = Sha256::new();
        let mut contents = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        while let Some(path) = pending.pop() {
            check_cancel(cancel)?;
            let delete = access == Access::Remove || (access == Access::Rename && path == root);
            let file = win::open(&path, false, delete)?;
            let metadata = file.metadata()?;
            let directory = metadata.is_dir();
            if !directory && access == Access::Remove && metadata.permissions().readonly() {
                return Err(io::Error::other("文件为只读，保留原件"));
            }
            let id = win::identity(&file)?;
            members.update(serde_json::to_vec(&id)?);
            if !directory {
                members.update(metadata.last_write_time().to_le_bytes());
            }
            hash_name(&mut contents, path.strip_prefix(root).unwrap().as_os_str());
            contents.update([directory as u8]);
            if directory {
                let mut children = Vec::new();
                for child in fs::read_dir(&path)? {
                    check_cancel(cancel)?;
                    let child = child?;
                    if !valid_name(&child.file_name()) {
                        return Err(io::Error::other("包含无法安全处理的文件名"));
                    }
                    children.push(child.path());
                }
                children.sort();
                pending.extend(children.into_iter().rev());
            } else {
                hash_data(&mut contents, &file, &mut buffer, cancel)?;
            }
            let names = win::streams(&path, &file)?;
            contents.update((names.len() as u64).to_le_bytes());
            for name in &names {
                hash_name(&mut contents, name);
                let mut full = path.as_os_str().to_owned();
                full.push(name);
                let stream = win::open_stream(Path::new(&full))?;
                hash_data(&mut contents, &stream, &mut buffer, cancel)?;
                streams.push(stream);
            }
            entries.push(Entry {
                path,
                file,
                directory,
                modified: metadata.last_write_time(),
                names,
            });
        }
        let stamp = Stamp {
            id: win::identity(&entries[0].file)?,
            members: members.finalize().into(),
            contents: contents.finalize().into(),
        };
        Ok(Self {
            stamp,
            entries,
            streams,
        })
    }

    pub fn copy(&self, stage: &Path, moving: bool, cancel: &AtomicBool) -> io::Result<()> {
        if self
            .entries
            .iter()
            .any(|entry| entry.directory && !entry.names.is_empty())
        {
            return Err(io::Error::other("目录带有附加数据流，无法完整复制"));
        }
        let mut dirs = Vec::new();
        let root = &self.entries[0].path;
        for entry in &self.entries {
            check_cancel(cancel)?;
            let relative = entry.path.strip_prefix(root).unwrap();
            let target = if relative.as_os_str().is_empty() {
                stage.to_owned()
            } else {
                stage.join(relative)
            };
            if entry.directory {
                fs::create_dir(&target)?;
                dirs.push(win::open(&target, true, false)?);
            } else {
                win::copy(&entry.path, &target, cancel)?;
                if moving {
                    win::flush(&target)?;
                }
            }
        }
        Ok(())
    }

    pub fn publish(mut self, target: &Path) -> io::Result<()> {
        self.check_members()?;
        self.streams.clear();
        self.entries.truncate(1);
        win::publish(&self.entries[0].file, target)
    }

    fn check_members(&self) -> io::Result<()> {
        // A folder can acquire children even with its handle held. Check the
        // entire set before touching any member, then use non-recursive deletes.
        let paths: HashSet<_> = self.entries.iter().map(|entry| &entry.path).collect();
        for entry in &self.entries {
            if entry.directory {
                for child in fs::read_dir(&entry.path)? {
                    if !paths.contains(&child?.path()) {
                        return Err(io::Error::other("目录新增了项目，已停止操作"));
                    }
                }
            } else if entry.file.metadata()?.last_write_time() != entry.modified {
                return Err(io::Error::other("文件发生变化，已停止操作"));
            }
            if win::streams(&entry.path, &entry.file)? != entry.names {
                return Err(io::Error::other("附加数据流发生变化，已停止操作"));
            }
        }
        Ok(())
    }

    pub fn remove(self) -> io::Result<()> {
        self.check_members()?;
        drop(self.streams);
        for entry in self.entries.into_iter().rev() {
            win::remove(entry.file)?;
        }
        Ok(())
    }
}
