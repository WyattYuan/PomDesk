use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Align {
    Left,
    Center,
    Right,
    Fill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Renderer {
    #[default]
    Auto,
    Hardware,
    Software,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

macro_rules! style_fields {
    ($($name:ident:$kind:ty=$initial:expr),* $(,)?) => {
        #[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
        #[serde(default)]
        pub struct Style { $(pub $name:$kind,)* }

        impl Default for Style {
            fn default()->Self{Self{$($name:$initial,)*}}
        }

        #[derive(Clone,Copy,Default,Debug,PartialEq,Eq,Serialize,Deserialize)]
        #[serde(default)]
        pub struct Overrides { $(pub $name:Option<$kind>,)* }

        impl From<Style> for Overrides {
            fn from(s:Style)->Self {Self{$($name: Some(s.$name),)*}}
        }

        impl Settings {
            pub fn style(&self,id:u64)->Style{
                let custom=self.boxes.get(&id).copied().unwrap_or_default();
                let mut s=Style{$($name:custom.$name.unwrap_or(self.defaults.$name),)*};
                s.icon_size=s.icon_size.clamp(32,80);
                s.opacity=s.opacity.clamp(0,100);
                s.whole_opacity=s.whole_opacity.clamp(0,100);
                s.border_opacity=s.border_opacity.clamp(0,100);
                s.radius=s.radius.clamp(0,24);
                s.title_size=s.title_size.clamp(10,32);
                s.tab_size=s.tab_size.clamp(10,32);
                s.label_size=s.label_size.clamp(10,32);
                s
            }
        }
    };
}

style_fields! {
    icon_size:i32=55, opacity:i32=13, radius:i32=12,
    blur:bool=true, labels:bool=true, internal:bool=true,
    locked:bool=false, auto_fold:bool=false, sort:bool=false,
    hover_tabs:bool=false, border:bool=true, show_title:bool=true, folder_icon:bool=true,
    background_color:u32=0, whole_opacity:i32=100, hover_visible:bool=false, border_opacity:i32=25,
    title_bottom:bool=false, title_align:Align=Align::Center, tab_position:Edge=Edge::Top, tab_align:Align=Align::Fill,
    title_size:i32=12, tab_size:i32=12, label_size:i32=13,
    title_color:u32=0xffffff, tab_color:u32=0xffffff, label_color:u32=0xffffff,
    title_shadow:bool=true, tab_shadow:bool=true, label_shadow:bool=true,
    categories:bool=false, hide_empty:bool=false,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fonts {
    pub title: String,
    pub tab: String,
    pub label: String,
    pub background: String,
}

impl Default for Fonts {
    fn default() -> Self {
        Self {
            title: "Microsoft YaHei UI".into(),
            tab: "Microsoft YaHei UI".into(),
            label: "Microsoft YaHei UI".into(),
            background: String::new(),
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontOverrides {
    pub title: Option<String>,
    pub tab: Option<String>,
    pub label: Option<String>,
    pub background: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub defaults: Style,
    pub boxes: BTreeMap<u64, Overrides>,
    pub fonts: Fonts,
    pub custom_fonts: BTreeMap<u64, FontOverrides>,
    pub snap: bool,
    pub double_click_hide: bool,
    pub rules: Rules,
    pub loose: BTreeSet<String>,
    pub hotkey: bool,
    pub hotkey_text: String,
    pub animations: bool,
    pub show_hidden: bool,
    pub recent: bool,
    pub login_startup: bool,
    pub renderer: Renderer,
    pub theme: ThemeChoice,
    pub backup_days: u32,
    pub backup_path: String,
    pub storage_root: String,
}

impl Settings {
    pub fn fonts(&self, id: u64) -> Fonts {
        let Some(fonts) = self.custom_fonts.get(&id) else {
            return self.fonts.clone();
        };
        Fonts {
            title: fonts.title.as_ref().unwrap_or(&self.fonts.title).clone(),
            tab: fonts.tab.as_ref().unwrap_or(&self.fonts.tab).clone(),
            label: fonts.label.as_ref().unwrap_or(&self.fonts.label).clone(),
            background: fonts
                .background
                .as_ref()
                .unwrap_or(&self.fonts.background)
                .clone(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            defaults: Style::default(),
            boxes: BTreeMap::new(),
            fonts: Fonts::default(),
            custom_fonts: BTreeMap::new(),
            snap: true,
            double_click_hide: true,
            rules: Rules::default(),
            loose: BTreeSet::new(),
            hotkey: false,
            hotkey_text: String::new(),
            animations: true,
            show_hidden: false,
            recent: false,
            login_startup: false,
            renderer: Renderer::Auto,
            theme: ThemeChoice::System,
            backup_days: 7,
            backup_path: String::new(),
            storage_root: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub startup: bool,
    pub realtime: bool,
    pub rename: bool,
    pub hidden: bool,
    pub folder_shortcuts: bool,
    pub entries: Vec<Rule>,
    pub exclude: String,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub enabled: bool,
    pub target: String,
    pub patterns: String,
    pub name: String,
    pub extensions: String,
    pub automatic: bool,
}

impl Default for Rules {
    fn default() -> Self {
        let entries = [
            ("目录", "<dir>", ""),
            ("快捷方式", "*", "lnk;url;appref-ms"),
            (
                "文档",
                "*",
                "doc;docx;xls;xlsx;ppt;pptx;pdf;ofd;txt;md;rtf;csv;wps;et;dps;odt;ods;odp",
            ),
            (
                "图片",
                "*",
                "jpg;jpeg;png;bmp;gif;webp;svg;tif;tiff;heic;avif;ico",
            ),
            ("压缩", "*", "zip;rar;7z;tar;gz;bz2;xz;tgz;zst"),
            ("其它", "*", ""),
        ];
        Self {
            startup: false,
            realtime: false,
            rename: false,
            hidden: false,
            folder_shortcuts: false,
            entries: entries
                .into_iter()
                .map(|(target, patterns, extensions)| Rule {
                    enabled: true,
                    target: target.into(),
                    name: target.into(),
                    patterns: patterns.into(),
                    extensions: extensions.into(),
                    automatic: false,
                })
                .collect(),
            exclude: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoxKind {
    Mapped,
    Storage,
    Notes,
    Recent,
    Legacy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxInfo {
    pub tab_count: usize,
    pub kind: BoxKind,
    pub offline: bool,
    pub can_open: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum CliPath {
    #[default]
    Unavailable,
    Off,
    On,
    External,
}

#[derive(Serialize, Deserialize)]
pub struct Opening {
    #[serde(default)]
    pub default_storage: Option<String>,
    #[serde(default)]
    pub default_backup: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub startup_legacy: bool,
    #[serde(default)]
    pub cli_path: CliPath,
    pub system: Option<(bool, bool)>,
    pub settings: Settings,
    pub boxes: Vec<(u64, String)>,
    pub scope: Option<u64>,
    #[serde(default)]
    pub mappings: BTreeMap<u64, String>,
    #[serde(default)]
    pub box_info: BTreeMap<u64, BoxInfo>,
    #[serde(default)]
    pub targets: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupInfo {
    pub id: String,
    pub date: String,
    pub displays: String,
    pub manual: bool,
    pub boxes: Vec<[i32; 4]>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub moved: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MoveItem {
    pub source: String,
    pub destination: String,
    pub category: String,
}

#[derive(Serialize, Deserialize)]
pub enum EditorEvent {
    Manage(Management),
    Ready,
    Preview(u64, Settings),
    Save(u64, Settings),
}

#[derive(Serialize, Deserialize)]
pub enum CommandToEditor {
    Show(Option<u64>),
    PreviewDesktop,
    Migration,
    Refresh(Box<Opening>),
    BoxInfo(BTreeMap<u64, BoxInfo>),
    Applied(Box<Opening>),
    Rejected(u64, String),
    Done,
    Error(String),
    Notice(String),
    Report(String),
    Backups(Vec<BackupInfo>),
    Collection(Vec<MoveItem>, usize),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Management {
    New,
    Map,
    Backup,
    Restore,
    Startup,
    Hotkey,
    Organize,
    Undo,
    ListBackups,
    RestoreBackup(String),
    DeleteBackup(String),
    ImportConfig(String),
    ExportConfig(String),
    CheckUpdates,
    Collect(Vec<String>),
    UndoFiles,
    /// Box id, original mapped root when the picker opened, and replacement.
    ChangeMapping(u64, String, String),
    Reconnect(u64),
    OpenFolder(u64),
    MapPath(String),
    PreviewMigration,
    ReorderDesktop,
    NewNotes,
    ResetBox(u64),
    Dissolve(u64),
    RenameBox(u64, String),
    UpdateFrom(String),
    MigrateStartup,
    SetCliPath(bool),
    LastReport,
}

fn wildcard(mut pattern: &str, mut name: &str) -> bool {
    let mut retry = None;
    while let Some(ch) = name.chars().next() {
        match pattern.chars().next() {
            Some('*') => {
                pattern = &pattern[1..];
                retry = Some((pattern, name.chars()));
            }
            Some(p) if p == '?' || p == ch => {
                pattern = &pattern[p.len_utf8()..];
                name = &name[ch.len_utf8()..];
            }
            _ => {
                let Some((tail, previous)) = &mut retry else {
                    return false;
                };
                pattern = tail;
                previous.next();
                name = previous.as_str();
            }
        }
    }
    pattern.trim_matches('*').is_empty()
}

fn matches_patterns(patterns: &str, name: &str, dir: bool) -> bool {
    let name = name.to_lowercase();
    patterns.split(';').any(|p| match p.trim() {
        "" => false,
        "<dir>" => dir,
        pattern => wildcard(&pattern.to_lowercase(), &name),
    })
}

impl Rules {
    pub fn matching(&self, name: &str, dir: bool) -> Option<&Rule> {
        if matches_patterns(&self.exclude, name, dir) {
            return None;
        }
        self.entries
            .iter()
            .find(|r| r.enabled && r.matches(name, dir))
    }
}

impl Rule {
    pub fn matches(&self, name: &str, dir: bool) -> bool {
        if !self.extensions.trim().is_empty() {
            let Some((_, ext)) = name.rsplit_once('.') else {
                return false;
            };
            if dir
                || ext.is_empty()
                || !self.extensions.split(';').any(|s| {
                    s.trim()
                        .trim_start_matches("*.")
                        .trim_start_matches('.')
                        .eq_ignore_ascii_case(ext)
                })
            {
                return false;
            }
        }
        matches_patterns(&self.patterns, name, dir)
    }
    pub fn invalid_target(&self) -> bool {
        self.target.trim().is_empty()
            || self.target.trim().chars().count() > 128
            || self.target.trim().chars().any(char::is_control)
    }
    pub fn invalid_patterns(&self) -> bool {
        self.patterns.split(';').all(|p| p.trim().is_empty())
    }
}
