use crate::{
    geometry::{Hit, Point},
    host,
    model::{Content, Group, Sort},
};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        System::Com::*,
        UI::{Controls::*, Shell::*, WindowsAndMessaging::*},
    },
};

mod choice;
pub(crate) use choice::choose;

pub unsafe fn message(h: HWND, text: &str) {
    MessageBoxW(
        Some(h),
        &HSTRING::from(text),
        w!("PomDesk"),
        MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
    );
}
pub unsafe fn confirm(h: HWND, text: &str) -> bool {
    MessageBoxW(
        Some(h),
        &HSTRING::from(text),
        w!("PomDesk"),
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_SETFOREGROUND,
    ) == IDYES
}
pub unsafe fn tray(h: HWND, remove: bool) -> Result<()> {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: h,
        uID: 1,
        ..Default::default()
    };
    if remove {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        return Ok(());
    }
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = host::TRAY;
    data.hIcon = host::icon()?;
    for (dst, src) in data
        .szTip
        .iter_mut()
        .zip("PomDesk · 左键打开设置中心".encode_utf16())
    {
        *dst = src;
    }
    if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
        Shell_NotifyIconW(NIM_ADD, &data).ok()?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    New,
    Map,
    AddTab,
    MapTab,
    Rename,
    RemoveTab,
    Lock,
    Sort(Sort),
    Descending(bool),
    FoldersFirst,
    Dates,
    Compact,
    RestoreTitle,
    Split,
    Detach,
    Remove,
    Fold,
    Folder,
    Quit,
    ArrangeDesktop,
    CollectDesktop,
    Undo,
    ChangeFolder,
    Settings,
    BoxSettings,
    NewNotes,
    Recent,
    Transfer(crate::transfer::Action),
    Cancel,
    Location,
    Forget,
}
pub(crate) mod icons {
    include!(concat!(env!("OUT_DIR"), "/menu_icons.rs"));
}
struct Popup {
    menu: HMENU,
    actions: Vec<Action>,
}
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.menu);
        }
    }
}
impl Popup {
    unsafe fn new() -> Result<Self> {
        Ok(Self {
            menu: CreatePopupMenu()?,
            actions: Vec::new(),
        })
    }
    unsafe fn item(&mut self, a: Action, label: &str) -> Result<()> {
        self.actions.push(a);
        AppendMenuW(
            self.menu,
            MF_STRING,
            self.actions.len(),
            &HSTRING::from(label.replace('&', "&&")),
        )
    }
    unsafe fn submenu(&mut self, label: &str, items: &[(Action, &str)]) -> Result<()> {
        let sub = CreatePopupMenu()?;
        if let Err(e) = AppendMenuW(self.menu, MF_POPUP, sub.0 as usize, &HSTRING::from(label)) {
            let _ = DestroyMenu(sub);
            return Err(e);
        }
        // The parent now owns the child HMENU. Command IDs share one table.
        for &(action, title) in items {
            self.actions.push(action);
            AppendMenuW(sub, MF_STRING, self.actions.len(), &HSTRING::from(title))?;
        }
        Ok(())
    }
    unsafe fn show(self, h: HWND, p: Point, dpi: u32, dark: bool) -> Option<Action> {
        use icons::*;
        let answer = crate::glass::track(h, self.menu, p, dpi, dark, |id, title| {
            if id == u32::MAX {
                return Some(match title {
                    "整理盒子" => SLIDERS_HORIZONTAL,
                    "管理组合" => LAYOUT_GRID,
                    "新建独立盒子" => SQUARE_PLUS,
                    _ => COPY_PLUS,
                });
            }
            let act = self.actions.get(id.wrapping_sub(1) as usize)?;
            Some(match act {
                Action::New => SQUARE_PLUS,
                Action::AddTab => COPY_PLUS,
                Action::Map | Action::MapTab | Action::ChangeFolder | Action::CollectDesktop => {
                    FOLDER_PLUS
                }
                Action::RemoveTab | Action::Remove if title.contains("组合") => GRID_2X2_X,
                Action::RemoveTab | Action::Remove | Action::Forget => SQUARE_X,
                Action::Split | Action::Detach => UNGROUP,
                Action::Location | Action::Folder => EXTERNAL_LINK,
                Action::Rename => PENCIL_LINE,
                Action::Fold if title == "展开" => CHEVRON_DOWN,
                Action::Fold => CHEVRON_UP,
                Action::Lock if title == "解锁" => LOCK_OPEN,
                Action::Lock => LOCK,
                Action::BoxSettings | Action::Settings => SETTINGS,
                Action::Quit => POWER,
                Action::NewNotes => NOTEBOOK_PEN,
                Action::Recent | Action::Undo => HISTORY,
                Action::Compact | Action::ArrangeDesktop => LAYOUT_GRID,
                _ => return None,
            })
        });
        match answer {
            Ok(Some(cmd)) => self.actions.get(cmd.wrapping_sub(1) as usize).copied(),
            Ok(None) => None,
            Err(_) => self.run(h, p),
        }
    }
    unsafe fn checked(&self, action: Action, yes: bool) {
        if yes {
            if let Some(i) = self.actions.iter().position(|a| *a == action) {
                CheckMenuItem(self.menu, (i + 1) as u32, (MF_BYCOMMAND | MF_CHECKED).0);
            }
        }
    }
    unsafe fn line(&self) -> Result<()> {
        AppendMenuW(self.menu, MF_SEPARATOR, 0, PCWSTR::null())
    }
    unsafe fn run(self, h: HWND, pt: Point) -> Option<Action> {
        let _ = SetForegroundWindow(h);
        let pos = TrackPopupMenu(
            self.menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            None,
            h,
            None,
        )
        .0;
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
        self.actions.get(pos.checked_sub(1)? as usize).copied()
    }
}
unsafe fn tray_popup() -> Result<Popup> {
    let mut m = Popup::new()?;
    m.item(Action::ArrangeDesktop, "整理桌面")?;
    m.item(Action::CollectDesktop, "收纳桌面文件")?;
    m.line()?;
    m.item(Action::Settings, "设置中心")?;
    m.item(Action::Quit, "退出")?;
    Ok(m)
}
pub unsafe fn tray_menu(h: HWND, pt: Point, dpi: u32, dark: bool) -> Result<Option<Action>> {
    Ok(tray_popup()?.show(h, pt, dpi, dark))
}
pub unsafe fn drop_menu(
    h: HWND,
    pt: Point,
    dpi: u32,
    dark: bool,
    keys: crate::ole::Keys,
) -> Result<Option<crate::transfer::Action>> {
    use crate::transfer::Action::*;
    let mut m = Popup::new()?;
    for (action, label) in [
        (Move, "移动到此处"),
        (Copy, "复制到此处"),
        (Link, "在此处创建快捷方式"),
    ] {
        if keys.allows(action) {
            m.item(Action::Transfer(action), label)?;
        }
    }
    m.line()?;
    m.item(Action::Cancel, "取消")?;
    Ok(match m.show(h, pt, dpi, dark) {
        Some(Action::Transfer(action)) => Some(action),
        _ => None,
    })
}
pub unsafe fn recent_menu(h: HWND, pt: Point, dpi: u32, dark: bool) -> Result<Option<Action>> {
    let mut m = Popup::new()?;
    m.item(Action::Location, "打开文件所在位置")?;
    m.item(Action::Forget, "从最近使用中移除")?;
    Ok(m.show(h, pt, dpi, dark))
}

pub struct MenuState {
    pub undo: bool,
    pub locked: bool,
    pub title: bool,
    pub dark: bool,
    pub dpi: u32,
}
unsafe fn group_popup(g: &Group, hit: Hit, state: &MenuState) -> Result<Popup> {
    let mut m = Popup::new()?;
    let index = if let Hit::Tab(i) = hit { i } else { g.active };
    let tab = &g.tabs[index];
    let multi = g.tabs.len() > 1;
    m.submenu(
        "添加标签",
        &[
            (Action::AddTab, "普通标签…"),
            (Action::MapTab, "映射文件夹…"),
        ],
    )?;
    m.submenu(
        "新建独立盒子",
        &[
            (Action::New, "普通盒子…"),
            (Action::Map, "映射盒子…"),
            (Action::NewNotes, "文本盒子"),
            (Action::Recent, "最近使用"),
        ],
    )?;
    if multi {
        let mut items = Vec::new();
        if !state.locked {
            items.extend([
                (Action::Detach, "脱离组合盒子"),
                (Action::Split, "分离组合盒子"),
            ]);
        }
        items.push((Action::Remove, "解散组合盒子…"));
        m.submenu("管理组合", &items)?;
    }
    m.line()?;
    if tab.root().is_some() {
        m.item(Action::Folder, "在资源管理器中打开")?;
        if matches!(tab.content, Content::Folder(_)) {
            m.item(Action::ChangeFolder, "更换映射目录…")?;
        }
    }
    if !matches!(tab.content, Content::Notes(_) | Content::Recent) {
        let mut items = vec![
            (Action::Sort(Sort::Manual), "手动排列"),
            (Action::Sort(Sort::Name), "名称"),
        ];
        if tab.root().is_some() {
            items.extend([
                (Action::Sort(Sort::Modified), "修改日期"),
                (Action::Sort(Sort::Created), "创建日期"),
                (Action::Sort(Sort::Kind), "文件类型"),
                (Action::Sort(Sort::Size), "大小"),
                (Action::Sort(Sort::Opens), "打开次数"),
            ]);
        }
        if tab.order.by != Sort::Manual {
            items.extend([
                (Action::Descending(false), "升序"),
                (Action::Descending(true), "降序"),
            ]);
            if tab.root().is_some() {
                items.push((Action::FoldersFirst, "文件夹优先"));
            }
        }
        if tab.root().is_some() {
            items.push((Action::Dates, "按时间分组"));
        }
        m.submenu("整理盒子", &items)?;
        m.checked(Action::Sort(tab.order.by), true);
        m.checked(Action::Descending(tab.order.descending), true);
        m.checked(Action::FoldersFirst, !tab.order.mixed);
        m.checked(Action::Dates, tab.order.dates);
    }
    if !matches!(tab.content, Content::Notes(_)) {
        m.item(
            Action::Compact,
            if tab.compact {
                "大图标"
            } else {
                "紧凑列表"
            },
        )?;
    }
    m.item(
        Action::Rename,
        if multi {
            "重命名标签…"
        } else {
            "重命名盒子…"
        },
    )?;
    if !state.title {
        m.item(Action::RestoreTitle, "显示标题栏")?;
    }
    m.item(Action::Fold, if g.folded { "展开" } else { "收起" })?;
    m.item(Action::Lock, if state.locked { "解锁" } else { "锁定" })?;
    if state.undo {
        m.item(Action::Undo, "撤销上次布局更改")?;
    }
    m.line()?;
    m.item(
        if multi {
            Action::RemoveTab
        } else {
            Action::Remove
        },
        "解散盒子…",
    )?;
    m.item(Action::BoxSettings, "设置中心")?;
    Ok(m)
}
pub unsafe fn group_menu(
    h: HWND,
    g: &Group,
    hit: Hit,
    p: Point,
    state: MenuState,
) -> Result<Option<Action>> {
    Ok(group_popup(g, hit, &state)?.show(h, p, state.dpi, state.dark))
}

pub unsafe fn notify(h: HWND, text: &str) {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as _,
        hWnd: h,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    for (unit, ch) in data.szInfoTitle.iter_mut().zip("PomDesk".encode_utf16()) {
        *unit = ch;
    }
    for (unit, ch) in data.szInfo.iter_mut().take(255).zip(text.encode_utf16()) {
        *unit = ch;
    }
    let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
}

struct Prompt {
    limit: usize,
    selection: isize,
    title: String,
    value: String,
}
unsafe extern "system" fn prompt_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    if m == WM_INITDIALOG {
        SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
        let prompt = &*(l.0 as *const Prompt);
        let _ = SetWindowTextW(h, &HSTRING::from(&prompt.title));
        let _ = SetDlgItemTextW(h, 1, w!("确定"));
        let _ = SetDlgItemTextW(h, 2, w!("取消"));
        if let Ok(edit) = GetDlgItem(Some(h), 103) {
            SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(prompt.limit)), None);
            let _ = SetWindowTextW(edit, &HSTRING::from(&prompt.value));
            SendMessageW(
                edit,
                EM_SETSEL,
                Some(WPARAM(0)),
                Some(LPARAM(prompt.selection)),
            );
        }
        return 1;
    }
    if m == WM_COMMAND {
        match w.0 & 0xffff {
            1 => {
                let mut buf = [0; 260];
                let n = GetDlgItemTextW(h, 103, &mut buf) as usize;
                let name = String::from_utf16_lossy(&buf[..n]).trim().to_string();
                if name.is_empty() {
                    message(h, "名称不能为空。");
                    return 1;
                }
                let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut Prompt;
                if !ptr.is_null() {
                    (*ptr).value = name;
                }
                let _ = EndDialog(h, 1);
                return 1;
            }
            2 => {
                let _ = EndDialog(h, 0);
                return 1;
            }
            _ => {}
        }
    }
    0
}
pub unsafe fn ask(h: HWND, title: &str, value: &str) -> Option<String> {
    prompt_text(h, title, value, 128, -1)
}
pub unsafe fn ask_filename(h: HWND, value: &str, dir: bool) -> Option<String> {
    let stem = if dir {
        value
    } else {
        Path::new(value)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(value)
    };
    prompt_text(
        h,
        "重命名",
        value,
        255,
        stem.encode_utf16().count() as isize,
    )
}
unsafe fn prompt_text(
    h: HWND,
    title: &str,
    value: &str,
    limit: usize,
    selection: isize,
) -> Option<String> {
    let mut prompt = Prompt {
        limit,
        selection,
        title: format!("PomDesk · {title}"),
        value: value.into(),
    };
    let answer = DialogBoxParamW(
        Some(host::module().ok()?),
        PCWSTR(102 as *const u16),
        Some(h),
        Some(prompt_proc),
        LPARAM(&mut prompt as *mut _ as isize),
    );
    (answer == 1).then_some(prompt.value)
}
unsafe fn item_path(item: IShellItem) -> Result<PathBuf> {
    let raw = item.GetDisplayName(SIGDN_FILESYSPATH)?;
    let path = std::ffi::OsString::from_wide(raw.as_wide());
    CoTaskMemFree(Some(raw.0.cast()));
    Ok(PathBuf::from(path))
}
pub unsafe fn pick(h: HWND, folder: bool) -> Result<Vec<PathBuf>> {
    pick_dialog(
        h,
        folder,
        if folder {
            w!("选择要映射的文件夹")
        } else {
            w!("选择 PomDesk 配置备份")
        },
    )
}
unsafe fn pick_dialog(h: HWND, folder: bool, title: PCWSTR) -> Result<Vec<PathBuf>> {
    let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
    dialog.SetOptions(
        dialog.GetOptions()?
            | FOS_FORCEFILESYSTEM
            | FOS_DONTADDTORECENT
            | FOS_NOCHANGEDIR
            | FOS_NODEREFERENCELINKS
            | if folder {
                FOS_PICKFOLDERS
            } else {
                FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST
            },
    )?;
    dialog.SetTitle(title)?;
    if let Err(e) = dialog.Show(Some(h)) {
        if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
            return Ok(vec![]);
        }
        return Err(e);
    }
    let items = dialog.GetResults()?;
    (0..items.GetCount()?)
        .map(|i| item_path(items.GetItemAt(i)?))
        .collect()
}
unsafe fn shell_open(owner: Option<HWND>, path: &Path, verb: PCWSTR) -> bool {
    let r = ShellExecuteW(
        owner,
        verb,
        &HSTRING::from(path.as_os_str()),
        PCWSTR::null(),
        PCWSTR::null(),
        SW_SHOWNORMAL,
    );
    r.0 as usize > 32
}
pub unsafe fn open(h: HWND, path: &Path) {
    if !shell_open(Some(h), path, PCWSTR::null()) {
        message(h, "无法打开该项目。请检查路径或文件关联。")
    }
}

pub fn open_folder(path: &Path) -> std::io::Result<()> {
    // Hold the verified directory chain until Shell has accepted the request.
    let _guard = crate::transfer::Directory::lock(path, false)?;
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let opened = shell_open(None, path, w!("explore"));
        CoUninitialize();
        if !opened {
            return Err(std::io::Error::other("无法启动文件资源管理器。"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commands_are_scoped_to_box_and_combination() {
        unsafe {
            assert_eq!(
                tray_popup().unwrap().actions,
                [
                    Action::ArrangeDesktop,
                    Action::CollectDesktop,
                    Action::Settings,
                    Action::Quit
                ]
            );
            let mut g = Group {
                id: 1,
                active: 0,
                folded: false,
                tabs: vec![crate::config::folder(r"C:\docs".into())],
                rect: crate::model::Placement {
                    display: "".into(),
                    x: 0,
                    y: 0,
                    w: 360,
                    h: 260,
                },
            };
            let state = MenuState {
                undo: false,
                locked: false,
                title: true,
                dark: false,
                dpi: 96,
            };
            let single = group_popup(&g, Hit::Blank, &state).unwrap();
            assert!(single.actions.contains(&Action::ChangeFolder));
            assert!(!single.actions.contains(&Action::Split));
            assert_eq!(
                GetMenuState(
                    single.menu,
                    (single
                        .actions
                        .iter()
                        .position(|a| *a == Action::Sort(Sort::Name))
                        .unwrap()
                        + 1) as u32,
                    MF_BYCOMMAND
                ) & MF_CHECKED.0,
                MF_CHECKED.0
            );
            g.tabs.push(crate::config::links("乙"));
            let multi = group_popup(&g, Hit::Tab(1), &state).unwrap();
            assert!(multi.actions.contains(&Action::Detach));
            assert!(multi.actions.contains(&Action::RemoveTab));
            assert!(!multi.actions.contains(&Action::ChangeFolder));
        }
    }
}
