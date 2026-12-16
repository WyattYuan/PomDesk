use crate::{rules::Rule, settings::Settings};
use std::cell::RefCell;
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::*,
        System::SystemServices::{SS_CENTERIMAGE, SS_ETCHEDHORZ},
        UI::{
            Controls::*,
            Input::KeyboardAndMouse::{EnableWindow, SetFocus},
            WindowsAndMessaging::*,
        },
    },
};

const BOX_PAGE: u16 = 10;
const RULE_PAGE: u16 = 11;
const SCOPE: u16 = 100;
const RESET: u16 = 101;
const TBM_GETPOS: u32 = WM_USER;
const SLIDER: u16 = 110;
const VALUE: u16 = 120;
const INHERIT: u16 = 130;
const CHOICE: u16 = 140;
const TAKEOVER: u16 = 200;
const SNAP: u16 = 201;
const STARTUP: u16 = 202;
const REALTIME: u16 = 203;
const LIST: u16 = 204;
const ADD: u16 = 205;
const REMOVE: u16 = 206;
const UP: u16 = 207;
const DOWN: u16 = 208;
const TARGET: u16 = 209;
const PATTERNS: u16 = 210;
const ENABLED: u16 = 211;
const EXCLUDE: u16 = 212;

// Windows owns font scaling, tab order
// and per-monitor relayout of every control, including the hidden page.
struct Template(Vec<u16>);

impl Template {
    fn string(&mut self, s: &str) {
        self.0.extend(s.encode_utf16().chain([0]));
    }

    fn add(&mut self, id: u16, class: &str, text: &str, [x, y, w, h]: [u16; 4], flags: u32) {
        let mut style = WS_CHILD.0 | flags;
        if !(200..300).contains(&id) {
            style |= WS_VISIBLE.0;
        }
        if class != "STATIC" {
            style |= WS_TABSTOP.0;
        }
        if !self.0.len().is_multiple_of(2) {
            self.0.push(0);
        }
        self.0[4] += 1;
        self.0
            .extend([style as u16, (style >> 16) as u16, 0, 0, x, y, w, h, id]);
        self.string(class);
        self.string(text);
        self.0.push(0);
    }
    fn label(&mut self, id: u16, text: &str, x: u16, y: u16, width: u16) {
        self.add(id, "STATIC", text, [x, y, width, 14], SS_CENTERIMAGE.0);
    }
    fn button(&mut self, id: u16, text: &str, x: u16, y: u16, width: u16) {
        self.add(
            id,
            "BUTTON",
            text,
            [x, y, width, 16],
            if id == 1 { BS_DEFPUSHBUTTON as u32 } else { 0 },
        );
    }
    fn check(&mut self, id: u16, text: &str, x: u16, y: u16, width: u16) {
        self.add(
            id,
            "BUTTON",
            text,
            [x, y, width, 14],
            BS_AUTOCHECKBOX as u32,
        );
    }
}

fn template() -> Vec<u32> {
    let style =
        WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0 | (DS_CENTER | DS_SETFONT | DS_MODALFRAME) as u32;
    let mut t = Template(vec![
        style as u16,
        (style >> 16) as u16,
        0,
        0,
        0,
        0,
        0,
        320,
        256,
        0,
        0,
    ]);
    t.string("PomDesk 设置");
    t.0.push(10);
    t.string("Microsoft YaHei UI");
    let tabs = (BS_AUTORADIOBUTTON | BS_PUSHLIKE) as u32;
    t.add(
        BOX_PAGE,
        "BUTTON",
        "盒子外观与行为",
        [12, 10, 148, 19],
        tabs | WS_GROUP.0,
    );
    t.add(RULE_PAGE, "BUTTON", "桌面整理", [160, 10, 148, 19], tabs);
    let combo = CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0;
    t.label(150, "应用到", 14, 39, 50);
    t.add(
        SCOPE,
        "COMBOBOX",
        "",
        [68, 39, 166, 120],
        combo | WS_GROUP.0,
    );
    t.button(RESET, "重置", 240, 38, 66);
    for (i, title) in ["图标大小", "背景暗度", "圆角半径"].iter().enumerate() {
        let i = i as u16;
        let y = 63 + i * 19;
        t.label(151 + i, title, 14, y, 54);
        t.add(
            SLIDER + i,
            "msctls_trackbar32",
            "",
            [68, y, 142, 15],
            TBS_NOTICKS,
        );
        t.label(VALUE + i, "", 216, y, 34);
        t.check(INHERIT + i, "跟随全局", 250, y, 60);
    }
    t.add(155, "STATIC", "", [12, 121, 296, 1], SS_ETCHEDHORZ.0);
    for (i, title) in [
        "背景模糊",
        "显示名称",
        "盒内浏览映射目录",
        "按名称排序",
        "自动折叠",
        "锁定位置和大小",
    ]
    .iter()
    .enumerate()
    {
        let i = i as u16;
        let x = 14 + i % 2 * 151;
        let y = 128 + i / 2 * 32;
        t.label(160 + i, title, x, y, 141);
        t.add(CHOICE + i, "COMBOBOX", "", [x, y + 14, 141, 64], combo);
    }

    t.check(TAKEOVER, "收纳桌面图标", 14, 36, 142);
    t.check(SNAP, "拖动盒子时吸附", 165, 36, 142);
    t.check(STARTUP, "启动时整理", 14, 52, 142);
    t.check(REALTIME, "自动整理新增项目", 165, 52, 142);
    t.label(
        220,
        "整理规则　从上到下，优先使用第一条匹配的规则",
        14,
        71,
        294,
    );
    t.add(
        LIST,
        "LISTBOX",
        "",
        [14, 88, 237, 71],
        WS_VSCROLL.0 | WS_BORDER.0 | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
    );
    for (i, name) in ["新增", "删除", "上移", "下移"].iter().enumerate() {
        t.button(ADD + i as u16, name, 257, 88 + i as u16 * 18, 49);
    }
    let edit = WS_BORDER.0 | ES_AUTOHSCROLL as u32;
    t.label(221, "目标标签", 14, 164, 52);
    t.add(TARGET, "EDIT", "", [68, 164, 184, 14], edit);
    t.check(ENABLED, "启用", 260, 164, 46);
    t.label(222, "匹配", 14, 182, 52);
    t.add(PATTERNS, "EDIT", "", [68, 182, 238, 14], edit);
    t.label(223, "全局排除", 14, 200, 52);
    t.add(EXCLUDE, "EDIT", "", [68, 200, 238, 14], edit);
    t.label(
        224,
        "用分号分隔，支持 * 和 ?，例如 *.pdf;报告?.docx;<dir>（文件夹）",
        14,
        215,
        294,
    );
    t.add(3, "STATIC", "", [12, 230, 296, 1], SS_ETCHEDHORZ.0);
    t.button(1, "保存", 178, 235, 62);
    t.button(2, "取消", 246, 235, 62);

    // DLGTEMPLATE requires DWORD alignment.
    t.0.push(0);
    t.0.as_chunks::<2>()
        .0
        .iter()
        .map(|v| v[0] as u32 | ((v[1] as u32) << 16))
        .collect()
}

#[derive(Clone, Copy)]
struct Dialog(HWND);

impl Dialog {
    unsafe fn item(self, id: u16) -> HWND {
        GetDlgItem(Some(self.0), id as i32).unwrap_or_default()
    }
    unsafe fn send(self, id: u16, msg: u32, w: usize, l: isize) -> isize {
        SendMessageW(self.item(id), msg, Some(WPARAM(w)), Some(LPARAM(l))).0
    }
    unsafe fn set(self, id: u16, text: &str) {
        let _ = SetWindowTextW(self.item(id), &HSTRING::from(text));
    }
    unsafe fn get(self, id: u16) -> String {
        let h = self.item(id);
        let mut buf = vec![0; GetWindowTextLengthW(h) as usize + 1];
        let n = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..n as usize])
    }
    unsafe fn enable(self, id: u16, enabled: bool) {
        let _ = EnableWindow(self.item(id), enabled);
    }
    unsafe fn check(self, id: u16, checked: bool) {
        self.send(id, BM_SETCHECK, checked as usize, 0);
    }
    unsafe fn checked(self, id: u16) -> bool {
        self.send(id, BM_GETCHECK, 0, 0) != 0
    }
    unsafe fn append(self, id: u16, text: &str) {
        self.send(
            id,
            if id == LIST {
                LB_ADDSTRING
            } else {
                CB_ADDSTRING
            },
            0,
            HSTRING::from(text).as_ptr() as isize,
        );
    }
    unsafe fn page(self, rules: bool) {
        self.check(BOX_PAGE, !rules);
        self.check(RULE_PAGE, rules);
        let mut child = GetWindow(self.0, GW_CHILD);
        while let Ok(h) = child {
            let id = GetDlgCtrlID(h);
            if id >= 100 {
                let _ = ShowWindow(
                    h,
                    if (id >= 200) == rules {
                        SW_SHOWNA
                    } else {
                        SW_HIDE
                    },
                );
            }
            child = GetWindow(h, GW_HWNDNEXT);
        }
    }
}

struct Editor<'a> {
    draft: Settings,
    entries: Vec<Rule>,
    boxes: &'a [(u64, String)],
    scope: Option<u64>,
    preview: &'a mut dyn FnMut(&Settings),
}

impl Editor<'_> {
    unsafe fn init(&self, d: Dialog) {
        d.append(SCOPE, "全局默认");
        let mut selected = 0;
        for (i, (id, name)) in self.boxes.iter().enumerate() {
            d.append(SCOPE, &format!("盒子 · {name}"));
            if Some(*id) == self.scope {
                selected = i + 1;
            }
        }
        d.send(SCOPE, CB_SETCURSEL, selected, 0);
        for (i, (min, max)) in [(32, 80), (0, 100), (0, 24)].into_iter().enumerate() {
            d.send(SLIDER + i as u16, TBM_SETRANGE, 1, min | (max << 16));
        }
        d.page(false);
        self.style(d);
        d.check(TAKEOVER, self.draft.takeover);
        d.check(SNAP, self.draft.snap);
        d.check(STARTUP, self.draft.rules.startup);
        d.check(REALTIME, self.draft.rules.realtime);
        d.set(EXCLUDE, &self.draft.rules.exclude);
        self.rules(d, 0);
    }

    unsafe fn style(&self, d: Dialog) {
        let global = &self.draft.defaults;
        let s = self.scope.map(|id| self.draft.style(id)).unwrap_or(*global);
        let o = self
            .scope
            .and_then(|id| self.draft.boxes.get(&id))
            .copied()
            .unwrap_or_default();
        d.set(
            RESET,
            if self.scope.is_some() {
                "全部跟随"
            } else {
                "恢复默认"
            },
        );
        for (i, (value, custom, unit)) in [
            (s.icon_size, o.icon_size, " px"),
            (s.opacity, o.opacity, "%"),
            (s.radius, o.radius, " px"),
        ]
        .into_iter()
        .enumerate()
        {
            let i = i as u16;
            let inherit = self.scope.is_some() && custom.is_none();
            d.send(SLIDER + i, TBM_SETPOS, 1, value as isize);
            d.set(VALUE + i, &format!("{value}{unit}"));
            d.check(INHERIT + i, inherit);
            d.enable(SLIDER + i, !inherit);
            let _ = ShowWindow(
                d.item(INHERIT + i),
                if self.scope.is_some() {
                    SW_SHOWNA
                } else {
                    SW_HIDE
                },
            );
        }
        for (i, (base, custom)) in [
            (global.blur, o.blur),
            (global.labels, o.labels),
            (global.internal, o.internal),
            (global.sort, o.sort),
            (global.auto_fold, o.auto_fold),
            (global.locked, o.locked),
        ]
        .into_iter()
        .enumerate()
        {
            let id = CHOICE + i as u16;
            d.send(id, CB_RESETCONTENT, 0, 0);
            d.append(id, "关闭");
            d.append(id, "开启");
            let index = if self.scope.is_some() {
                d.append(
                    id,
                    if base {
                        "跟随全局（开启）"
                    } else {
                        "跟随全局（关闭）"
                    },
                );
                custom.map_or(2, usize::from)
            } else {
                usize::from(base)
            };
            d.send(id, CB_SETCURSEL, index, 0);
        }
    }

    unsafe fn change_style(&mut self, d: Dialog, id: u16) {
        macro_rules! change {
            ($field:ident,$value:expr,$inherit:expr) => {{
                let value = $value;
                if let Some(key) = self.scope {
                    let o = self.draft.boxes.entry(key).or_default();
                    o.$field = (!$inherit).then_some(value);
                    if *o == Default::default() {
                        self.draft.boxes.remove(&key);
                    }
                } else {
                    self.draft.defaults.$field = value;
                }
            }};
        }
        if id == RESET {
            if let Some(key) = self.scope {
                self.draft.boxes.remove(&key);
            } else {
                self.draft.defaults = Default::default();
            }
            self.style(d);
        } else if id >= CHOICE {
            let n = d.send(id, CB_GETCURSEL, 0, 0);
            match id - CHOICE {
                0 => change!(blur, n == 1, n == 2),
                1 => change!(labels, n == 1, n == 2),
                2 => change!(internal, n == 1, n == 2),
                3 => change!(sort, n == 1, n == 2),
                4 => change!(auto_fold, n == 1, n == 2),
                5 => change!(locked, n == 1, n == 2),
                _ => return,
            }
        } else {
            let i = if id >= INHERIT {
                id - INHERIT
            } else {
                id - SLIDER
            };
            let value = d.send(SLIDER + i, TBM_GETPOS, 0, 0) as i32;
            let inherit = d.checked(INHERIT + i);
            match i {
                0 => change!(icon_size, value, inherit),
                1 => change!(opacity, value, inherit),
                2 => change!(radius, value, inherit),
                _ => return,
            }
            if id >= INHERIT {
                self.style(d);
            } else {
                let unit = if i == 1 { "%" } else { " px" };
                d.set(VALUE + i, &format!("{value}{unit}"));
            }
        }
        (self.preview)(&self.draft);
    }

    unsafe fn rules(&self, d: Dialog, index: usize) {
        d.send(LIST, LB_RESETCONTENT, 0, 0);
        for r in &self.entries {
            d.append(LIST, &row(r));
        }
        d.send(LIST, LB_SETCURSEL, index, 0);
        self.select(d, index);
    }
    unsafe fn select(&self, d: Dialog, index: usize) {
        let entries = &self.entries;
        let r = entries.get(index);
        for id in [REMOVE, TARGET, PATTERNS, ENABLED] {
            d.enable(id, r.is_some());
        }
        d.enable(UP, r.is_some() && index > 0);
        d.enable(DOWN, index < entries.len().saturating_sub(1));
        d.set(TARGET, r.map_or("", |r| r.target.as_str()));
        d.set(PATTERNS, r.map_or("", |r| r.patterns.as_str()));
        d.check(ENABLED, r.is_some_and(|r| r.enabled));
    }
    unsafe fn edit_rule(&mut self, d: Dialog, id: u16) {
        let index = d.send(LIST, LB_GETCURSEL, 0, 0) as usize;
        let entries = &mut self.entries;
        if id == ADD {
            let at = entries
                .iter()
                .position(|r| r.patterns.split(';').any(|p| p.trim() == "*"))
                .unwrap_or(entries.len());
            entries.insert(
                at,
                Rule {
                    enabled: true,
                    target: String::new(),
                    patterns: String::new(),
                },
            );
            self.rules(d, at);
            let _ = SetFocus(Some(d.item(TARGET)));
            return;
        }
        let Some(r) = entries.get_mut(index) else {
            return;
        };
        match id {
            LIST => self.select(d, index),
            REMOVE => {
                entries.remove(index);
                let next = index.min(entries.len().saturating_sub(1));
                self.rules(d, next);
            }
            UP | DOWN => {
                let next = if id == UP {
                    index.saturating_sub(1)
                } else {
                    index + 1
                };
                if next < entries.len() {
                    entries.swap(index, next);
                    self.rules(d, next);
                }
            }
            _ => {
                match id {
                    TARGET => r.target = d.get(id),
                    PATTERNS => r.patterns = d.get(id),
                    ENABLED => r.enabled = d.checked(id),
                    _ => return,
                }
                let top = d.send(LIST, LB_GETTOPINDEX, 0, 0);
                d.send(LIST, LB_DELETESTRING, index, 0);
                d.send(
                    LIST,
                    LB_INSERTSTRING,
                    index,
                    HSTRING::from(row(r)).as_ptr() as isize,
                );
                d.send(LIST, LB_SETCURSEL, index, 0);
                d.send(LIST, LB_SETTOPINDEX, top as usize, 0);
            }
        }
    }
    unsafe fn save(&mut self, d: Dialog) {
        for (index, r) in self.entries.iter_mut().enumerate() {
            r.target = r.target.trim().to_owned();
            r.patterns = r.patterns.trim().to_owned();
            let invalid_target = r.invalid_target();
            if invalid_target || r.invalid_patterns() {
                let missing = if invalid_target { TARGET } else { PATTERNS };
                d.page(true);
                self.rules(d, index);
                MessageBoxW(
                    Some(d.0),
                    if invalid_target {
                        w!("请填写 1 到 128 个字符的目标标签，不能包含控制字符。")
                    } else {
                        w!("请填写匹配条件，或删除这条规则。")
                    },
                    w!("PomDesk 设置"),
                    MB_ICONINFORMATION,
                );
                let _ = SetFocus(Some(d.item(missing)));
                return;
            }
        }
        self.draft.rules.entries = std::mem::take(&mut self.entries);
        self.draft.takeover = d.checked(TAKEOVER);
        self.draft.snap = d.checked(SNAP);
        self.draft.rules.startup = d.checked(STARTUP);
        self.draft.rules.realtime = d.checked(REALTIME);
        self.draft.rules.exclude = d.get(EXCLUDE).trim().to_owned();
        let _ = EndDialog(d.0, 1);
    }
    unsafe fn command(&mut self, d: Dialog, id: u16, code: u32) {
        match id {
            1 => self.save(d),
            2 => {
                let _ = EndDialog(d.0, 0);
            }
            BOX_PAGE | RULE_PAGE if code == BN_CLICKED => {
                d.page(id == RULE_PAGE);
                if id == BOX_PAGE {
                    self.style(d);
                }
            }
            SCOPE if code == CBN_SELCHANGE => {
                let index = d.send(SCOPE, CB_GETCURSEL, 0, 0);
                self.scope = self.boxes.get((index - 1) as usize).map(|v| v.0);
                self.style(d);
            }
            _ if code == BN_CLICKED && (id == RESET || (INHERIT..INHERIT + 3).contains(&id)) => {
                self.change_style(d, id)
            }
            _ if code == CBN_SELCHANGE && (CHOICE..CHOICE + 6).contains(&id) => {
                self.change_style(d, id)
            }
            LIST if code == LBN_SELCHANGE => self.edit_rule(d, id),
            ADD..=DOWN | ENABLED if code == BN_CLICKED => self.edit_rule(d, id),
            TARGET | PATTERNS if code == EN_CHANGE => self.edit_rule(d, id),
            _ => {}
        }
    }
}

fn row(rule: &Rule) -> String {
    let prefix = if rule.enabled { "" } else { "[停用] " };
    let target = if rule.target.is_empty() {
        "新规则"
    } else {
        &rule.target
    };
    format!("{prefix}{target}　　{}", rule.patterns)
}

unsafe extern "system" fn procedure(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    let d = Dialog(h);
    if m == WM_INITDIALOG {
        SetWindowLongPtrW(h, GWLP_USERDATA, l.0);
    } else if m != WM_COMMAND && m != WM_HSCROLL {
        return 0;
    }
    // Setting edit text sends nested WM_COMMAND notifications synchronously.
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<Editor>;
    let Some(editor) = ptr.as_ref() else { return 0 };
    let Ok(mut e) = editor.try_borrow_mut() else {
        return 0;
    };
    match m {
        WM_INITDIALOG => e.init(d),
        WM_COMMAND => e.command(d, w.0 as u16, (w.0 >> 16) as u32),
        WM_HSCROLL if l.0 != 0 => {
            let id = GetDlgCtrlID(HWND(l.0 as _)) as u16;
            if (SLIDER..SLIDER + 3).contains(&id) && w.0 as u16 != TB_ENDTRACK as u16 {
                e.change_style(d, id);
            }
        }
        _ => return 0,
    }
    1
}

pub unsafe fn edit(
    owner: HWND,
    settings: &Settings,
    boxes: &[(u64, String)],
    initial: Option<u64>,
    preview: &mut dyn FnMut(&Settings),
) -> Option<Settings> {
    let state = RefCell::new(Editor {
        draft: settings.clone(),
        entries: settings.rules.entries.clone(),
        boxes,
        scope: initial.filter(|id| boxes.iter().any(|b| b.0 == *id)),
        preview,
    });
    let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_BAR_CLASSES,
    });
    let template = template();
    let result = DialogBoxIndirectParamW(
        Some(crate::host::module().ok()?),
        template.as_ptr().cast(),
        Some(owner),
        Some(procedure),
        LPARAM(std::ptr::from_ref(&state) as isize),
    );
    (result == 1).then(|| state.into_inner().draft)
}
