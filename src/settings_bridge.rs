use crate::{host, preferences::*};
use std::{
    io::{self, BufRead, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
};
use windows::Win32::{Foundation::*, UI::WindowsAndMessaging::PostMessageW};

pub struct Session {
    child: Child,
    commands: Sender<CommandToEditor>,
    events: Receiver<EditorEvent>,
    pub original: Settings,
    pub preview: Option<Settings>,
    pub ready: bool,
}
impl Session {
    pub fn start(
        hub: HWND,
        opening: Opening,
        lab: bool,
        layout: &std::path::Path,
    ) -> io::Result<Self> {
        let path = std::env::current_exe()?.with_file_name("pomdesk-settings.exe");
        let mut cmd = Command::new(path);
        cmd.arg("--hosted").arg("--layout-file").arg(layout);
        if lab {
            cmd.arg("--lab");
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (commands, rx) = mpsc::channel::<CommandToEditor>();
        let (tx, events) = mpsc::channel();
        let original = opening.settings.clone();
        std::thread::spawn(move || {
            if send_line(&mut stdin, &opening).is_err() {
                return;
            }
            for command in rx {
                if send_line(&mut stdin, &command).is_err() {
                    break;
                }
            }
        });
        let addr = hub.0 as isize;
        std::thread::spawn(move || {
            for line in io::BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(event) = serde_json::from_str::<EditorEvent>(&line) else {
                    break;
                };
                if tx.send(event).is_err() {
                    return;
                }
                wake(addr);
            }
            drop(tx);
            wake(addr);
        });
        Ok(Self {
            child,
            commands,
            events,
            original,
            preview: None,
            ready: false,
        })
    }
    pub fn tell(&self, command: CommandToEditor) {
        let _ = self.commands.send(command);
    }
    pub fn open_folder(&self, path: std::path::PathBuf) -> io::Result<()> {
        // A network drive can disappear between the last scan and the click.
        // Keep both validation and Shell activation off the desktop thread.
        let replies = self.commands.clone();
        std::thread::Builder::new().spawn(move || {
            let reply = match crate::ui::open_folder(&path) {
                Ok(()) => CommandToEditor::Done,
                Err(e) => CommandToEditor::Error(format!("无法打开文件夹。{e}")),
            };
            let _ = replies.send(reply);
        })?;
        Ok(())
    }
    pub fn drain(&self) -> (Vec<EditorEvent>, bool) {
        let mut events = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(e) => events.push(e),
                Err(e) => return (events, e == mpsc::TryRecvError::Disconnected),
            }
        }
    }
}
fn wake(addr: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(addr as _)), host::SETTINGS, WPARAM(0), LPARAM(0));
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
        }
        let result = self.child.wait();
        if std::env::var_os("POMDESK_TEST_EDITOR").is_some() {
            if let Ok(status) = result {
                println!("EDITOR exit={:?}", status.code());
            }
        }
    }
}
fn send_line(out: &mut impl Write, event: &impl serde::Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, event)?;
    out.write_all(b"\n")?;
    out.flush()
}
