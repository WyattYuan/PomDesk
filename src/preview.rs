use serde::Deserialize;
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};
use windows::Win32::{
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    UI::{
        Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_LWIN, VK_RWIN, VK_SPACE},
        Shell::{
            FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_ProgramFiles,
            FOLDERID_ProgramFilesX86,
        },
    },
};

#[derive(Deserialize, PartialEq)]
struct Shortcut {
    code: u16,
    ctrl: bool,
    shift: bool,
    alt: bool,
    win: bool,
}

impl Shortcut {
    fn space(&self) -> bool {
        self.code == VK_SPACE.0 && !(self.ctrl || self.shift || self.alt || self.win)
    }

    fn matches_peek(&self, settings: &serde_json::Value) -> bool {
        let props = &settings["properties"];
        (self.space() && props["EnableSpaceToActivate"]["value"] == true)
            || Shortcut::deserialize(&props["ActivationShortcut"]).is_ok_and(|other| *self == other)
    }
}

fn installed(root: &Path, relative: &str) -> Option<PathBuf> {
    // Only consider fixed paths under known install roots, never PATH or the selected directory.
    let linked = |file: &Path| {
        fs::symlink_metadata(file).map_or(true, |m| {
            m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        })
    };
    if !root.is_absolute() || linked(root) {
        return None;
    }
    let mut file = root.to_owned();
    for part in Path::new(relative) {
        file.push(part);
        if linked(&file) {
            return None;
        }
    }
    file.is_file().then_some(file)
}

fn peek_enabled(local: &Path, shortcut: &Shortcut) -> bool {
    let dir = local.join(r"Microsoft\PowerToys");
    let load = |file: &str| {
        let bytes = fs::read(dir.join(file)).ok()?;
        serde_json::from_slice::<serde_json::Value>(
            bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
        )
        .ok()
    };
    load("settings.json").is_some_and(|s| s["enabled"]["Peek"] == true)
        && load(r"Peek\settings.json").is_some_and(|s| shortcut.matches_peek(&s))
}

fn seer_ignores(ini: &str, path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    let mut general = false;
    for line in ini.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            general = line.eq_ignore_ascii_case("[General]");
        } else if general {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim().eq_ignore_ascii_case("ignored_extensions") {
                    return value.trim().trim_matches('"').split(',').any(|item| {
                        item.trim()
                            .trim_start_matches('.')
                            .eq_ignore_ascii_case(extension)
                    });
                }
            }
        }
    }
    false
}

fn launch(exe: &Path, paths: &[PathBuf]) -> bool {
    Command::new(exe)
        .current_dir(exe.parent().unwrap())
        .args(paths)
        .spawn()
        .is_ok()
}

/// # Safety
/// Call from the foreground box's input thread, once per key press.
pub unsafe fn preview(
    paths: &[PathBuf],
    key: VIRTUAL_KEY,
    ctrl: bool,
    shift: bool,
    alt: bool,
) -> bool {
    if paths.is_empty() || paths.iter().any(|path| !path.is_absolute()) {
        return false;
    }
    let win = GetKeyState(VK_LWIN.0.into()) < 0 || GetKeyState(VK_RWIN.0.into()) < 0;
    let shortcut = Shortcut {
        code: key.0,
        ctrl,
        shift,
        alt,
        win,
    };
    if !(shortcut.space() || ctrl || shift || alt || win) {
        return false;
    }
    let Some(local) = crate::config::known(&FOLDERID_LocalAppData) else {
        return false;
    };
    let program_files = crate::config::known(&FOLDERID_ProgramFiles);
    let x86 = crate::config::known(&FOLDERID_ProgramFilesX86);
    let programs = local.join("Programs");
    let find = |relative: &str| {
        program_files
            .iter()
            .chain(&x86)
            .chain([&programs])
            .find_map(|root| installed(root, relative))
    };
    if shortcut.space() {
        if let Some(exe) = find(r"QuickLook\QuickLook.exe") {
            return launch(&exe, &paths[..1]);
        }
        if let Some(exe) = find(r"Seer\Seer.exe") {
            let ini = crate::config::known(&FOLDERID_Documents)
                .map(|dir| dir.join(r"Seer\user.ini"))
                .filter(|path| path.is_file())
                .unwrap_or_else(|| local.join(r"Corey\Seer\user.ini"));
            if fs::read_to_string(ini).is_ok_and(|text| seer_ignores(&text, &paths[0])) {
                return false;
            }
            return launch(&exe, &paths[..1]);
        }
    }

    let peek = r"PowerToys\WinUI3Apps\PowerToys.Peek.UI.exe";
    let exe = installed(&local, peek).or_else(|| installed(program_files.as_ref()?, peek));
    exe.is_some_and(|exe| peek_enabled(&local, &shortcut) && launch(&exe, paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peek_has_independent_space_and_custom_shortcuts() {
        let mut settings = serde_json::json!({"properties":{
            "ActivationShortcut":{"code":80,"ctrl":true,"shift":true,"win":false,"alt":false},
            "EnableSpaceToActivate":{"value":false}
        }});
        let mut key = Shortcut {
            code: VK_SPACE.0,
            ctrl: false,
            shift: false,
            win: false,
            alt: false,
        };
        assert!(!key.matches_peek(&settings));
        settings["properties"]["EnableSpaceToActivate"]["value"] = true.into();
        assert!(key.matches_peek(&settings));
        key.ctrl = true;
        assert!(!key.matches_peek(&settings));
        key.code = 80;
        key.shift = true;
        assert!(key.matches_peek(&settings));
        key.win = true;
        assert!(!key.matches_peek(&settings));
        assert!(!key.matches_peek(&serde_json::Value::Null));
    }

    #[test]
    fn seer_exclusions_are_extension_specific() {
        let ini = "[General]\nignored_extensions=exe, MSI\n";
        assert!(seer_ignores(ini, Path::new("Installer.msi")));
        assert!(!seer_ignores(ini, Path::new("Installer.msi.txt")));
    }
}
