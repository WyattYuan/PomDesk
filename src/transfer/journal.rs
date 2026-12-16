use super::{
    tree::{exists, parent, validate, Directory, Stamp},
    win::Identity,
    Action,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Plan {
    pub action: Action,
    pub source: PathBuf,
    pub target: PathBuf,
    pub source_id: Identity,
    pub from: Identity,
    pub to: Identity,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) enum State {
    Running {
        ready: Option<Stamp>,
    },
    Done(Stamp),
    Returning {
        stamp: Stamp,
        target: PathBuf,
        ready: Option<Stamp>,
    },
    Removing(Stamp),
    Undone,
    Aborted,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Record {
    #[serde(skip)]
    path: PathBuf,
    pub plan: Plan,
    pub state: State,
    // Legacy completed moves have already been handled by the UI. Only a
    // freshly completed move (including a recovered one) needs delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<Delivery>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Delivery {
    pub target: PathBuf,
    pub parent: Identity,
    pub id: Identity,
}

impl Record {
    pub fn begin(path: PathBuf, plan: Plan) -> io::Result<Self> {
        let record = Self {
            path,
            plan,
            state: State::Running { ready: None },
            pending: None,
        };
        if exists(&record.path)? {
            return Err(io::Error::other("传输记录已存在"));
        }
        record.save()?;
        Ok(record)
    }

    pub fn load(path: PathBuf) -> io::Result<Self> {
        let file = super::win::open(&path, false, false)?;
        let mut record: Self = serde_json::from_reader(file)?;
        record.path = path;
        validate(&record.plan.source)?;
        validate(&record.plan.target)?;
        parent(&record.plan.source)?;
        parent(&record.plan.target)?;
        if let State::Returning { target, .. } = &record.state {
            validate(target)?;
            if parent(target)? != parent(&record.plan.source)? {
                return Err(io::Error::other("撤销记录中的目录不一致"));
            }
        }
        if let Some(item) = &record.pending {
            validate(&item.target)?;
            let consistent = match record.state {
                State::Undone => {
                    parent(&item.target)? == parent(&record.plan.source)?
                        && item.parent == record.plan.from
                }
                State::Done(stamp)
                | State::Returning { stamp, .. }
                | State::Running { ready: Some(stamp) } => {
                    item.target == record.plan.target
                        && item.parent == record.plan.to
                        && item.id == stamp.id
                }
                _ => false,
            };
            if !consistent || record.plan.action != Action::Move {
                return Err(io::Error::other("归还记录与移动目标不一致"));
            }
        }
        Ok(record)
    }

    fn save(&self) -> io::Result<()> {
        let temp = self.path.with_extension(format!("{}.tmp", now()));
        let bytes = serde_json::to_vec(self)?;
        let mut file = File::create_new(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, &self.path)
    }

    pub fn update(&mut self, state: State) -> io::Result<()> {
        self.state = state;
        self.save()
    }

    pub fn complete(&mut self, plan: &Plan, stamp: Stamp, returning: bool) -> io::Result<()> {
        if plan.action == Action::Move {
            self.pending = Some(Delivery {
                target: plan.target.clone(),
                parent: if returning {
                    self.plan.from
                } else {
                    self.plan.to
                },
                id: stamp.id,
            });
        }
        self.update(if returning {
            State::Undone
        } else {
            State::Done(stamp)
        })
    }

    pub fn ticket(&self) -> Option<(PathBuf, Delivery)> {
        self.pending
            .as_ref()
            .map(|d| (self.path.clone(), d.clone()))
    }

    pub fn acknowledge(mut self, expected: &Delivery) -> io::Result<()> {
        // The worker may have undone a move since this snapshot was sent.
        if self.pending.as_ref() == Some(expected) {
            self.pending = None;
            self.save()?;
        }
        Ok(())
    }

    pub fn prepare(&mut self, stamp: Stamp) -> io::Result<()> {
        match &mut self.state {
            State::Running { ready } | State::Returning { ready, .. } => *ready = Some(stamp),
            _ => unreachable!(),
        }
        self.save()
    }

    pub fn restore(&self, target: PathBuf, stamp: Stamp) -> Plan {
        Plan {
            action: Action::Move,
            source: self.plan.target.clone(),
            target,
            source_id: stamp.id,
            from: self.plan.to,
            to: self.plan.from,
        }
    }

    pub fn stage_path(&self, plan: &Plan) -> PathBuf {
        let id = self.path.file_stem().unwrap().to_string_lossy();
        plan.target.with_file_name(format!(".pomdesk-{id}.partial"))
    }

    pub fn abort(&mut self) -> io::Result<()> {
        self.update(match self.state {
            State::Returning { stamp, .. } | State::Removing(stamp) => State::Done(stamp),
            _ => State::Aborted,
        })
    }
}

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

pub(super) struct Journal {
    path: PathBuf,
    pub dir: Directory,
    _writer: File,
}

impl Journal {
    pub fn open(path: &Path) -> io::Result<Self> {
        let dir = Directory::lock(path, true)?;
        let writer = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path.join("transfer.lock"))?;
        Ok(Self {
            path: path.to_owned(),
            dir,
            _writer: writer,
        })
    }

    fn files(&self) -> io::Result<Vec<(u128, PathBuf)>> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.path)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json") {
                let batch = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.split_once('-'))
                    .and_then(|(s, _)| s.parse::<u128>().ok())
                    .ok_or_else(|| io::Error::other("无法识别传输记录"))?;
                entries.push((batch, path));
            }
        }
        entries.sort_unstable();
        Ok(entries)
    }

    pub fn mark_shell_change(&self) -> io::Result<()> {
        if let Some((id, _)) = self.files()?.last() {
            let temp = self.path.join(format!("undo-{}.tmp", now()));
            let mut file = File::create_new(&temp)?;
            file.write_all(&id.to_le_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(temp, self.path.join("shell.boundary"))?;
        }
        Ok(())
    }
    pub fn undo_boundary(&self) -> io::Result<u128> {
        let path = self.path.join("shell.boundary");
        if !exists(&path)? {
            return Ok(0);
        }
        use std::io::Read;
        let mut bytes = [0u8; 16];
        let mut input = super::win::open(&path, false, false)?;
        input.read_exact(&mut bytes)?;
        Ok(u128::from_le_bytes(bytes))
    }
    pub fn next_batch(&self) -> io::Result<u128> {
        Ok(now().max(
            self.files()?
                .last()
                .map_or(0, |(id, _)| id.saturating_add(1)),
        ))
    }

    pub fn path(&self, batch: u128, index: usize) -> PathBuf {
        self.path.join(format!("{batch:032}-{index:08}.json"))
    }

    pub fn records(&self) -> io::Result<impl Iterator<Item = (u128, io::Result<Record>)>> {
        Ok(self
            .files()?
            .into_iter()
            .rev()
            .map(|(batch, path)| (batch, Record::load(path))))
    }
}
