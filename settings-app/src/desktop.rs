use super::*;
use gpui_kit::component::scroll::ScrollableElement;
use layout::*;
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub(super) enum Pick {
    Storage,
    Backup,
    Map,
    Remap(u64),
    Background,
    Import,
    Export,
    ImportRules,
    ExportRules,
    Update,
}

pub(super) enum Dialog {
    Report(&'static str, String),
    Rename(u64),
    Confirm(&'static str, String, Management),
    Restore(BackupInfo),
}

pub(super) struct Collection {
    items: Vec<MoveItem>,
    groups: BTreeMap<String, Vec<usize>>,
    expanded: BTreeSet<String>,
    skipped: BTreeSet<usize>,
    unmatched: usize,
}

impl Collection {
    pub fn new(items: Vec<MoveItem>, unmatched: usize) -> Self {
        let mut groups = BTreeMap::<String, Vec<usize>>::new();
        for (index, item) in items.iter().enumerate() {
            groups.entry(item.category.clone()).or_default().push(index);
        }
        Self {
            items,
            groups,
            expanded: BTreeSet::new(),
            skipped: BTreeSet::new(),
            unmatched,
        }
    }
    pub(super) fn selected(&self) -> Vec<String> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| (!self.skipped.contains(&i)).then_some(item.source.clone()))
            .collect()
    }
    pub fn view(&self, p: Palette, cx: &Context<Editor>) -> Div {
        column()
            .child(first_section("按类别核对来源与目标", p))
            .child(
                sub(
                    format!(
                        "预计移动 {} 项，未匹配 {} 项。未勾选的项目将留在原处。",
                        self.items.len() - self.skipped.len(),
                        self.unmatched
                    ),
                    p,
                )
                .my(px(12.)),
            )
            .children(
                self.groups
                    .iter()
                    .enumerate()
                    .map(|(index, (category, items))| {
                        let expanded = self.expanded.contains(category);
                        let count = items.iter().filter(|i| !self.skipped.contains(*i)).count();
                        let toggle = category.clone();
                        let batch = category.clone();
                        column()
                            .child(
                                line(p)
                                    .child(
                                        row()
                                            .id(("group", index))
                                            .flex_1()
                                            .gap(px(9.))
                                            .cursor_pointer()
                                            .child(
                                                icon(
                                                    if expanded {
                                                        "chevron-down"
                                                    } else {
                                                        "chevron-right"
                                                    },
                                                    16.,
                                                )
                                                .text_color(rgb(p.sub)),
                                            )
                                            .child(ellipsis(category.clone()))
                                            .child(sub(
                                                format!("{} / {} 项", count, items.len()),
                                                p,
                                            ))
                                            .on_click(cx.listener(move |e, _, _, cx| {
                                                if let Some(c) = e.collection.as_mut()
                                                    && !c.expanded.remove(&toggle)
                                                {
                                                    c.expanded.insert(toggle.clone());
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        pill(
                                            ("select", index),
                                            if count == items.len() {
                                                "取消全选"
                                            } else {
                                                "全选"
                                            },
                                            p,
                                        )
                                        .on_click(
                                            cx.listener(move |e, _, _, cx| {
                                                if let Some(c) = e.collection.as_mut() {
                                                    for i in &c.groups[&batch] {
                                                        if count == c.groups[&batch].len() {
                                                            c.skipped.insert(*i);
                                                        } else {
                                                            c.skipped.remove(i);
                                                        }
                                                    }
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                            .when(expanded, |d| {
                                d.children(items.iter().copied().map(|i| {
                                    let item = &self.items[i];
                                    line(p)
                                        .pl(px(24.))
                                        .child(
                                            column()
                                                .flex_1()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .text_size(px(13.))
                                                        .child(item.source.clone()),
                                                )
                                                .child(sub(
                                                    format!("移至 {}", item.destination),
                                                    p,
                                                )),
                                        )
                                        .child(
                                            switch(
                                                ("include", i),
                                                "收纳此项",
                                                !self.skipped.contains(&i),
                                                p,
                                            )
                                            .on_change(cx.listener(move |e, v: &bool, _, cx| {
                                                if let Some(c) = e.collection.as_mut() {
                                                    if *v {
                                                        c.skipped.remove(&i);
                                                    } else {
                                                        c.skipped.insert(i);
                                                    }
                                                }
                                                cx.notify();
                                            })),
                                        )
                                }))
                            })
                    }),
            )
    }
}

fn preview(info: &BackupInfo, p: Palette, width: f32, height: f32) -> Div {
    let mut area = div()
        .relative()
        .w(px(width))
        .h(px(height))
        .rounded(px(8.))
        .bg(rgb(p.hover))
        .overflow_hidden()
        .flex_shrink_0();
    if info.boxes.is_empty() {
        return area;
    }
    let min_x = info
        .boxes
        .iter()
        .map(|r| r[0] as f32)
        .fold(f32::INFINITY, f32::min);
    let min_y = info
        .boxes
        .iter()
        .map(|r| r[1] as f32)
        .fold(f32::INFINITY, f32::min);
    let max_x = info
        .boxes
        .iter()
        .map(|r| r[0] as f32 + r[2] as f32)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_y = info
        .boxes
        .iter()
        .map(|r| r[1] as f32 + r[3] as f32)
        .fold(f32::NEG_INFINITY, f32::max);
    let scale =
        ((width - 12.) / (max_x - min_x).max(1.)).min((height - 12.) / (max_y - min_y).max(1.));
    for [x, y, w, h] in &info.boxes {
        let left = (width - (max_x - min_x) * scale) * 0.5 + (*x as f32 - min_x) * scale;
        let top = (height - (max_y - min_y) * scale) * 0.5 + (*y as f32 - min_y) * scale;
        area = area.child(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px((*w as f32 * scale).max(2.)))
                .h(px((*h as f32 * scale).max(2.)))
                .rounded(px(3.))
                .bg(rgba((p.blue << 8) | 0x3c))
                .border_1()
                .border_color(rgb(p.blue)),
        );
    }
    area
}

impl Editor {
    pub(super) fn pick(&mut self, what: Pick, w: &mut Window, cx: &mut Context<Self>) {
        if !self.hosted || self.saving {
            return;
        }
        let original_mapping = if let Pick::Remap(id) = what {
            self.mappings.get(&id).cloned()
        } else {
            None
        };
        let directory = matches!(
            what,
            Pick::Storage | Pick::Backup | Pick::Map | Pick::Remap(_)
        );
        let export = match what {
            Pick::Export => Some("PomDesk.json"),
            Pick::ExportRules => Some("PomDesk-rules.json"),
            _ => None,
        };
        let files = if export.is_none() {
            Some(
                cx.prompt_for_paths(PathPromptOptions {
                    files: !directory,
                    directories: directory,
                    multiple: false,
                    prompt: Some(
                        match what {
                            Pick::Storage => "选择收纳根目录",
                            Pick::Backup => "选择备份目录",
                            Pick::Map | Pick::Remap(_) => "选择要映射的文件夹",
                            Pick::Update => "选择本地更新包（.zip）",
                            Pick::Background => "选择背景图片",
                            _ => "选择 JSON 文件",
                        }
                        .into(),
                    ),
                }),
            )
        } else {
            None
        };
        let save = export.map(|name| {
            let home = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_default();
            cx.prompt_for_new_path(&home, Some(name))
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = if let Some(files) = files {
                files
                    .await
                    .map(|res| res.map(|paths| paths.and_then(|paths| paths.into_iter().next())))
            } else if let Some(save) = save {
                save.await
            } else {
                return;
            };
            let _ = this.update_in(cx, |e, w, cx| match result {
                Ok(Ok(Some(path))) => e.picked(what, original_mapping, path, w, cx),
                Ok(Ok(None)) => {}
                _ => e.report("无法打开选择窗口，请重试。", true, cx),
            });
        })
        .detach();
    }
    fn picked(
        &mut self,
        what: Pick,
        original_mapping: Option<String>,
        path: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(value) = path.to_str().map(str::to_owned) else {
            self.report("路径包含无法保存的字符。", true, cx);
            return;
        };
        match what {
            Pick::Storage => {
                self.draft.storage_root = value;
                self.changed(cx);
            }
            Pick::Backup => {
                self.draft.backup_path = value;
                self.changed(cx);
            }
            Pick::Map => self.request(Management::MapPath(value), cx),
            Pick::Remap(id) => {
                if let Some(original) =
                    original_mapping.filter(|original| self.mappings.get(&id) == Some(original))
                {
                    self.request(Management::ChangeMapping(id, original, value), cx);
                } else {
                    self.report("映射已变化，请重新选择文件夹。", true, cx);
                }
            }
            Pick::Import => self.request(Management::ImportConfig(value), cx),
            Pick::Export => self.request(Management::ExportConfig(value), cx),
            Pick::Update => self.request(Management::UpdateFrom(value), cx),
            Pick::Background => {
                if !matches!(
                    path.extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .as_str(),
                    "png" | "jpg" | "jpeg" | "bmp" | "gif" | "tif" | "tiff"
                ) {
                    self.report("请选择 PNG、JPEG、BMP、GIF 或 TIFF 图片。", true, cx);
                    return;
                }
                self.set_font(FontSlot::Background, value, cx);
            }
            Pick::ImportRules => self.import_rules(&path, w, cx),
            Pick::ExportRules => self.export_rules(&path, w, cx),
        }
        cx.notify();
    }
    fn picker(
        &self,
        id: impl Into<ElementId>,
        text: &'static str,
        what: Pick,
        cx: &Context<Self>,
    ) -> Button {
        pill(id, text, self.palette())
            .disabled(self.saving || !self.hosted)
            .on_click(cx.listener(move |e, _, w, cx| e.pick(what, w, cx)))
    }
    pub(super) fn action(
        &self,
        id: impl Into<ElementId>,
        text: &'static str,
        command: Management,
        cx: &Context<Self>,
    ) -> Button {
        pill(id, text, self.palette())
            .disabled(self.saving || !self.hosted)
            .on_click(cx.listener(move |e, _, _, cx| e.request(command.clone(), cx)))
    }
    pub(super) fn operation(
        &self,
        label: &'static str,
        detail: &'static str,
        text: &'static str,
        command: Management,
        cx: &Context<Self>,
    ) -> Div {
        self.setting(label, detail, self.palette())
            .child(self.action(label, text, command, cx))
    }
    pub(super) fn flag(
        &self,
        label: &'static str,
        detail: &'static str,
        value: bool,
        field: fn(&mut Settings) -> &mut bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette();

        self.setting(label, detail, p)
            .child(switch(label, label, value, p).on_change(cx.listener(
                move |e, v: &bool, _, cx| {
                    *field(&mut e.draft) = *v;
                    e.changed(cx);
                },
            )))
    }
    pub(super) fn hotkey_row(&self, p: Palette, cx: &Context<Self>) -> Div {
        let label = if self.recording {
            "请按组合键…"
        } else if self.draft.hotkey_text.is_empty() {
            "设置快捷键"
        } else {
            &self.draft.hotkey_text
        };
        self.setting("临时置顶桌面", "再次按快捷键或 Esc 返回原窗口。", p)
            .when(!self.draft.hotkey_text.is_empty(), |r| {
                r.child(
                    Button::new("clear-key")
                        .ghost()
                        .label("清除")
                        .on_click(cx.listener(|e, _, _, cx| {
                            e.recording = false;
                            e.draft.hotkey = false;
                            e.draft.hotkey_text.clear();
                            e.changed(cx);
                        })),
                )
            })
            .child(
                pill("record", label.to_owned(), p).on_click(cx.listener(|e, _, w, cx| {
                    e.recording = !e.recording;
                    w.focus(&e.focus, cx);
                    e.message.clear();
                    cx.notify();
                })),
            )
    }
    pub(super) fn general(&self, p: Palette, cx: &Context<Self>) -> Div {
        let theme = match self.draft.theme {
            ThemeChoice::System => "跟随系统",
            ThemeChoice::Light => "浅色",
            ThemeChoice::Dark => "深色",
        };
        let renderer = match self.draft.renderer {
            Renderer::Auto => "自动",
            Renderer::Hardware => "硬件",
            Renderer::Software => "软件",
        };
        let custom = !self.draft.storage_root.is_empty();
        let root = if custom {
            self.draft.storage_root.clone()
        } else {
            self.default_storage
                .clone()
                .unwrap_or_else(|| "无法定位用户目录，请选择桌面以外的文件夹。".into())
        };
        column()
            .child(first_section("系统", p))
            .child(self.flag(
                "登录时启动 PomDesk",
                "",
                self.draft.login_startup,
                |s| &mut s.login_startup,
                cx,
            ))
            .when(self.startup_legacy && self.draft.login_startup, |d| {
                d.child(
                    self.setting("登录启动路径", "启动项仍指向旧版 PomDesk。", p)
                        .child(
                            pill("migrate-startup", "更新启动路径", p)
                                .disabled(self.saving || !self.hosted)
                                .on_click(cx.listener(|e, _, _, cx| {
                                    e.dialog = Some(Dialog::Confirm(
                                    "更新启动路径",
                                    "将登录启动项改为当前运行的 PomDesk？下次登录时将启动此版本。"
                                        .into(),
                                    Management::MigrateStartup,
                                ));
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child({
                let label = "将 pomdesk-cli 添加到 PATH";
                let detail = match self.cli_path {
                    CliPath::External => "已由其他方式添加，请在系统环境变量中管理。",
                    CliPath::Unavailable => "当前无法管理用户 PATH。",
                    _ => "更改后请重新启动终端或 Agent。",
                };
                let checked = matches!(self.cli_path, CliPath::On | CliPath::External);
                self.setting(label, detail, p).child(
                    switch("cli-path", label, checked, p)
                        .disabled(
                            self.saving
                                || !self.hosted
                                || matches!(
                                    self.cli_path,
                                    CliPath::External | CliPath::Unavailable
                                ),
                        )
                        .on_change(cx.listener(|e, enabled: &bool, _, cx| {
                            e.request(Management::SetCliPath(*enabled), cx);
                        })),
                )
            })
            .child(self.setting("设置中心主题", "", p).child(self.menu_button(
                "theme",
                theme,
                Menu::Theme,
                cx,
            )))
            .child(self.setting("绘制方式", "", p).child(self.menu_button(
                "renderer",
                renderer,
                Menu::Renderer,
                cx,
            )))
            .child(section("文件", p))
            .child(self.flag(
                "显示隐藏文件",
                "",
                self.draft.show_hidden,
                |s| &mut s.show_hidden,
                cx,
            ))
            .child(
                self.setting("收纳根目录", root, p)
                    .when(custom && self.default_storage.is_some(), |row| {
                        row.child(
                            pill("storage-reset", "使用默认", p)
                                .disabled(self.saving || !self.hosted)
                                .on_click(cx.listener(|e, _, _, cx| {
                                    e.draft.storage_root.clear();
                                    e.changed(cx);
                                })),
                        )
                    })
                    .child(self.picker("storage", "更改", Pick::Storage, cx)),
            )
    }
    pub(super) fn extensions(&self, p: Palette, cx: &Context<Self>) -> Div {
        column()
            .child(first_section("桌面盒子", p))
            .child(self.flag(
                "最近使用盒子",
                "显示 Windows 最近项目，移除记录不会删除原文件。",
                self.draft.recent,
                |s| &mut s.recent,
                cx,
            ))
            .child(self.operation(
                "文本盒子与提醒",
                "",
                "新建文本盒子",
                Management::NewNotes,
                cx,
            ))
    }
    pub(super) fn about(&self, p: Palette, cx: &Context<Self>) -> Div {
        column()
            .child(
                self.highlight("PomDesk", first_section("PomDesk", p), p)
                    .justify_between()
                    .child(sub(
                        format!("{}  ·  Windows x64", env!("CARGO_PKG_VERSION")),
                        p,
                    )),
            )
            .child(self.operation(
                "检查更新",
                "手动检查 GitHub 更新，下载和安装前会征求确认。",
                "检查更新",
                Management::CheckUpdates,
                cx,
            ))
            .child(
                self.setting("从本地更新", "选择 PomDesk 绿色版 ZIP 包。", p)
                    .child(self.picker("local-update", "选择更新包", Pick::Update, cx)),
            )
    }

    pub(super) fn backups(&self, p: Palette, cx: &Context<Self>) -> Div {
        let path = if self.draft.backup_path.is_empty() {
            &self.default_backup
        } else {
            &self.draft.backup_path
        };
        column()
            .child(first_section("自动备份", p))
            .child(
                self.setting("备份目录", path.to_owned(), p)
                    .when(!self.draft.backup_path.is_empty(), |d| {
                        d.child(
                            Button::new("default-folder")
                                .ghost()
                                .label("使用默认目录")
                                .on_click(cx.listener(|e, _, _, cx| {
                                    e.draft.backup_path.clear();
                                    e.changed(cx);
                                })),
                        )
                    })
                    .child(self.picker("backup-dir", "选择目录", Pick::Backup, cx)),
            )
            .child(
                self.setting(
                    "保留天数",
                    "当天配置有变化时自动备份，手动备份永久保留。",
                    p,
                )
                .child(
                    div()
                        .w(px(92.))
                        .child(Input::new(self.input(Field::Days)).aria_label("保留天数")),
                )
                .child("天"),
            )
            .child(
                self.setting("配置文件", "", p)
                    .child(self.picker("import", "导入配置", Pick::Import, cx))
                    .child(self.picker("export", "导出配置", Pick::Export, cx)),
            )
            .child(
                self.highlight("历史备份", section("历史备份", p), p)
                    .justify_between()
                    .child(
                        Button::new("refresh")
                            .ghost()
                            .small()
                            .size(px(28.))
                            .p_0()
                            .rounded(px(8.))
                            .tooltip("刷新备份列表")
                            .accessibility_label("刷新备份列表")
                            .child(icon("refresh-cw", 15.).text_color(rgb(p.sub)))
                            .disabled(self.saving || !self.hosted)
                            .on_click(
                                cx.listener(|e, _, _, cx| e.request(Management::ListBackups, cx)),
                            ),
                    ),
            )
            .when(
                self.backups.as_ref().is_none_or(Vec::is_empty) && !self.saving,
                |d| d.child(sub("暂无备份", p).mt(px(18.))),
            )
            .children(self.backups.iter().flatten().enumerate().map(|(i, b)| {
                let info = b.clone();
                let title = format!("删除 {} 的备份？", b.date);
                let id = b.id.clone();
                line(p)
                    .child(preview(b, p, 100., 58.))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(ellipsis(b.date.clone()))
                            .child(sub(
                                format!(
                                    "{}  ·  {}  ·  {} 个盒子",
                                    if b.manual { "手动" } else { "自动" },
                                    b.displays,
                                    b.boxes.len()
                                ),
                                p,
                            )),
                    )
                    .child(pill(("restore", i), "预览恢复", p).on_click(cx.listener(
                        move |e, _, _, cx| {
                            e.dialog = Some(Dialog::Restore(info.clone()));
                            cx.notify();
                        },
                    )))
                    .child(pill(("delete", i), "删除", p).on_click(cx.listener(
                        move |e, _, _, cx| {
                            e.dialog = Some(Dialog::Confirm(
                                "删除备份",
                                title.clone(),
                                Management::DeleteBackup(id.clone()),
                            ));
                            cx.notify();
                        },
                    )))
            }))
    }
    pub(super) fn collection_actions(&self, p: Palette, cx: &Context<Self>) -> Div {
        let count = self
            .collection
            .as_ref()
            .map_or(0, |c| c.items.len() - c.skipped.len());
        toolbar()
            .child(sub(format!("已选择 {count} 项"), p))
            .child(pill("back", "返回", p).on_click(cx.listener(|e, _, _, cx| {
                e.collection = None;
                e.message.clear();
                cx.notify();
            })))
            .child(
                primary("move", "确认移动", p)
                    .disabled(count == 0 || self.saving)
                    .on_click(cx.listener(|e, _, _, cx| {
                        if let Some(c) = e.collection.as_ref() {
                            e.request(Management::Collect(c.selected()), cx);
                        }
                    })),
            )
    }
    pub(super) fn dialog_view(&self, p: Palette, cx: &Context<Self>) -> Div {
        let report = matches!(self.dialog, Some(Dialog::Report(..)));
        let (title, content, confirm) = match self.dialog.as_ref().unwrap() {
            Dialog::Report(title, text) => (
                *title,
                column().gap(px(7.)).children(
                    text.lines()
                        .map(|line| div().flex_shrink_0().child(line.to_owned())),
                ),
                "关闭",
            ),
            Dialog::Rename(_) => (
                "重命名盒子",
                column().child(Input::new(self.input(Field::Rename)).aria_label("新名称")),
                "确定",
            ),
            Dialog::Confirm(title, text, _) => (*title, column().child(text.clone()), "确定"),
            Dialog::Restore(info) => {
                let mut details = column()
                    .gap(px(9.))
                    .items_center()
                    .child(preview(info, p, 390., 152.))
                    .child(sub(format!("{}  ·  {}", info.date, info.displays), p));
                for (label, items) in [
                    ("新增", &info.added),
                    ("移除", &info.removed),
                    ("移动", &info.moved),
                ] {
                    if !items.is_empty() {
                        details = details.child(div().w_full().child(format!(
                            "{label} {} 个  {}",
                            items.len(),
                            items.join("、")
                        )));
                    }
                }
                (
                    "恢复配置",
                    details.child(sub(
                        "恢复前自动备份当前配置。仅恢复配置与目录关联，文件内容保持不变。",
                        p,
                    )),
                    "恢复",
                )
            }
        };
        row()
            .absolute()
            .inset_0()
            .occlude()
            .justify_center()
            .bg(rgba(0x00000044))
            .child(
                popup(p)
                    .w(px(if report { 650. } else { 452. }))
                    .p(px(24.))
                    .gap(px(18.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        column()
                            .max_h(px(if report { 350. } else { 315. }))
                            .overflow_scrollbar()
                            .id("dialog-body")
                            .child(content.flex_shrink_0()),
                    )
                    .child(
                        row()
                            .justify_end()
                            .gap(px(10.))
                            .child(
                                pill("dismiss", if report { "复制全文" } else { "取消" }, p)
                                    .on_click(cx.listener(|e, _, _, cx| {
                                        if let Some(Dialog::Report(_, text)) = &e.dialog {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                text.clone(),
                                            ));
                                        } else {
                                            e.dialog = None;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                primary("confirm", confirm, p)
                                    .disabled(
                                        self.saving
                                            || matches!(self.dialog, Some(Dialog::Rename(_)))
                                                && self.text(Field::Rename, cx).is_empty(),
                                    )
                                    .on_click(cx.listener(|e, _, _, cx| {
                                        let command = match e.dialog.take() {
                                            Some(Dialog::Report(..)) => {
                                                cx.notify();
                                                return;
                                            }
                                            Some(Dialog::Confirm(_, _, command)) => command,
                                            Some(Dialog::Restore(b)) => {
                                                Management::RestoreBackup(b.id)
                                            }
                                            Some(Dialog::Rename(id)) => {
                                                Management::RenameBox(id, e.text(Field::Rename, cx))
                                            }
                                            None => return,
                                        };
                                        e.request(command, cx);
                                    })),
                            ),
                    ),
            )
    }
}
