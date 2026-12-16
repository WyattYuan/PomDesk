use super::*;
use desktop::Pick;
use layout::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BoxCommand {
    New,
    Map,
    Notes,
    Rename,
    Open,
    Reconnect,
    Remap,
    Reset,
    Dissolve,
}

impl BoxCommand {
    fn presentation(self) -> (&'static str, &'static str) {
        match self {
            Self::New => ("新建独立盒子", "box"),
            Self::Map => ("映射文件夹", "folder-plus"),
            Self::Notes => ("新建文本盒子", "file-text"),
            Self::Rename => ("重命名", "pencil"),
            Self::Open => ("打开所在文件夹", "folder-open"),
            Self::Reconnect => ("重新连接", "refresh-cw"),
            Self::Remap => ("修改映射路径", "folder-pen"),
            Self::Reset => ("恢复默认设置", "rotate-ccw"),
            Self::Dissolve => ("解散盒子", "square-x"),
        }
    }
    pub(super) fn label(self) -> &'static str {
        self.presentation().0
    }
    pub(super) fn icon(self) -> &'static str {
        self.presentation().1
    }
    pub(super) fn danger(self) -> bool {
        self == Self::Dissolve
    }
}

impl BoxInfo {
    pub(super) fn description(&self, mapping: Option<&str>) -> (&'static str, String) {
        if self.tab_count > 1 {
            return ("layers", format!("组合盒子 · {} 个页签", self.tab_count));
        }
        match self.kind {
            BoxKind::Mapped => {
                let path = mapping.unwrap_or("映射文件夹");
                if self.offline {
                    ("folder-x", format!("无法连接 · {path}"))
                } else {
                    ("folder", path.to_owned())
                }
            }
            BoxKind::Storage => ("box", "独立盒子".into()),
            BoxKind::Notes => ("file-text", "文本盒子".into()),
            BoxKind::Recent => ("clock", "最近使用".into()),
            BoxKind::Legacy => ("archive", "旧版引用".into()),
        }
    }

    fn commands(&self) -> Vec<BoxCommand> {
        use BoxCommand::*;
        let mut choices = vec![Rename];
        if self.can_open {
            choices.push(Open);
        }
        if self.kind == BoxKind::Mapped {
            if self.offline {
                choices.push(Reconnect);
            }
            choices.push(Remap);
        }
        choices.extend([Reset, Dissolve]);
        choices
    }
}

impl Editor {
    pub(super) fn box_detail(&self) -> bool {
        self.scope.is_some() && matches!(self.page, Page::Style | Page::Interaction)
    }

    pub(super) fn update_boxes(
        &mut self,
        boxes: Vec<(u64, String)>,
        targets: Vec<String>,
        mappings: BTreeMap<u64, String>,
        info: BTreeMap<u64, BoxInfo>,
    ) {
        if self.boxes != boxes || self.mappings != mappings || self.box_info != info {
            self.box_popup = None;
        }
        self.boxes = boxes;
        self.targets = targets;
        self.mappings = mappings;
        self.box_info = info;
        if self
            .scope
            .is_some_and(|id| !self.boxes.iter().any(|b| b.0 == id))
        {
            if self.box_detail() {
                self.page = Page::Manage;
            }
            self.scope = None;
        }
    }

    pub(super) fn info(&self, id: u64) -> BoxInfo {
        self.box_info.get(&id).cloned().unwrap_or_else(|| BoxInfo {
            tab_count: 1,
            kind: if self.mappings.contains_key(&id) {
                BoxKind::Mapped
            } else {
                BoxKind::Storage
            },
            offline: false,
            can_open: false,
        })
    }

    pub(super) fn box_commands(&self, id: Option<u64>) -> Vec<BoxCommand> {
        use BoxCommand::*;
        match id {
            None => vec![New, Map, Notes],
            Some(id) if self.boxes.iter().any(|b| b.0 == id) => self.info(id).commands(),
            Some(_) => vec![],
        }
    }

    pub(super) fn execute_box_command(
        &mut self,
        id: Option<u64>,
        cmd: BoxCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.box_popup = None;
        cx.notify();
        if self.saving || self.page != Page::Manage || self.collection.is_some() {
            return;
        }
        if !self.box_commands(id).contains(&cmd) {
            self.report("盒子状态已变化，请重新选择操作。", true, cx);
            return;
        }
        use BoxCommand::*;
        match (id, cmd) {
            (None, New) => self.request(Management::New, cx),
            (None, Map) => self.pick(Pick::Map, window, cx),
            (None, Notes) => self.request(Management::NewNotes, cx),
            (Some(id), Rename) => {
                let Some((_, name)) = self.boxes.iter().find(|b| b.0 == id) else {
                    return;
                };
                self.set_text(Field::Rename, name.clone(), window, cx);
                self.dialog = Some(Dialog::Rename(id));
                self.input(Field::Rename)
                    .update(cx, |input, cx| input.focus(window, cx));
            }
            // The host confirms once, including notes, all member tabs and file return choices.
            (Some(id), Dissolve) => self.request(Management::Dissolve(id), cx),
            (Some(id), Open) => self.request(Management::OpenFolder(id), cx),
            (Some(id), Reconnect) => self.request(Management::Reconnect(id), cx),
            (Some(id), Remap) => self.pick(Pick::Remap(id), window, cx),
            (Some(id), Reset) => self.request(Management::ResetBox(id), cx),
            _ => {}
        }
    }

    fn box_row(&self, i: usize, id: u64, name: &str, p: Palette, cx: &Context<Self>) -> Div {
        let (glyph, text) = self
            .info(id)
            .description(self.mappings.get(&id).map(String::as_str));
        let actions = row()
            .flex_shrink_0()
            .gap(px(4.))
            .child(
                Button::new(("box-settings", i))
                    .ghost()
                    .small()
                    .h(px(32.))
                    .px(px(11.))
                    .rounded(px(8.))
                    .accessibility_label(format!("{name} 的设置"))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(rgb(p.text))
                            .child("设置"),
                    )
                    .disabled(self.saving)
                    .on_click(cx.listener(move |e, _, win, cx| e.select_scope(Some(id), win, cx))),
            )
            .child(
                Button::new(("box-more", i))
                    .ghost()
                    .small()
                    .size(px(32.))
                    .p_0()
                    .rounded(px(8.))
                    .accessibility_label(format!("{name} 的更多操作"))
                    .child(icon("ellipsis", 18.).text_color(rgb(p.text)))
                    .disabled(self.saving)
                    .on_click(cx.listener(move |e, ev: &ClickEvent, win, cx| {
                        box_popup::open(e, Some(id), ev.position(), win, cx);
                    })),
            );
        column()
            .flex_shrink_0()
            .when(i > 0, |r| r.border_t_1().border_color(rgb(p.line)))
            .child(
                row()
                    .id(("box-row", i))
                    .mx(px(-8.))
                    .px(px(8.))
                    .gap(px(12.))
                    .h(px(64.))
                    .rounded(px(8.))
                    .hover(move |r| r.bg(rgb(p.hover)))
                    .child(icon(glyph, 18.).text_color(rgb(p.text)))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                ellipsis(name.to_owned())
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::NORMAL),
                            )
                            .child(
                                ellipsis(text)
                                    .text_size(px(12.))
                                    .line_height(px(18.))
                                    .text_color(rgb(p.sub)),
                            ),
                    )
                    .child(actions),
            )
    }

    pub(super) fn manage(&self, p: Palette, cx: &Context<Self>) -> Div {
        let create = Button::new("new-box")
            .ghost()
            .small()
            .h(px(30.))
            .px(px(8.))
            .rounded(px(8.))
            .accessibility_label("新建盒子")
            .disabled(self.saving)
            .child(
                row()
                    .gap(px(5.))
                    .text_size(px(14.))
                    .text_color(rgb(p.text))
                    .child(icon("plus", 16.).text_color(rgb(p.text)))
                    .child("新建盒子"),
            )
            .on_click(cx.listener(|e, ev: &ClickEvent, win, cx| {
                box_popup::open(e, None, ev.position(), win, cx);
            }));
        column()
            .child(
                self.highlight("盒子列表", first_section("盒子列表", p), p)
                    .justify_between()
                    .child(div().mt(px(-5.)).child(create)),
            )
            .children(
                self.boxes
                    .iter()
                    .enumerate()
                    .map(|(i, (id, label))| self.box_row(i, *id, label, p, cx)),
            )
            .when(self.boxes.is_empty(), |d| {
                d.child(sub("暂无盒子", p).py(px(20.)))
            })
            .child(section("桌面", p))
            .child(self.operation(
                "整理盒子外的图标（不执行收纳）",
                "",
                "整理",
                Management::ReorderDesktop,
                cx,
            ))
            .child(self.operation("撤销上次布局更改", "", "撤销布局", Management::Undo, cx))
    }
}
