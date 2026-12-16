use super::*;
use desktop::Pick;
use layout::*;

const ROW: f32 = 42.;
const HANDLE: f32 = 28.;

#[derive(Clone, Copy)]
struct RuleDrag(usize);

struct Preview {
    label: String,
    palette: Palette,
    grab: Point<Pixels>,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        row()
            .relative()
            .left(self.grab.x + px(16.))
            .top(self.grab.y - px(17.))
            .bg(rgb(p.panel))
            .text_color(rgb(p.text))
            .text_size(px(14.))
            .border_1()
            .border_color(rgb(p.border))
            .rounded(px(10.))
            .shadow_md()
            .px(px(10.))
            .gap(px(7.))
            .h(px(34.))
            .child(icon("grip-vertical", 15.).text_color(rgb(p.sub)))
            .child(ellipsis(self.label.clone()).max_w(px(210.)))
    }
}

pub(super) struct Reordering {
    from: usize,
    // The grip is at the start of each row. Keep its origin in unscrolled coordinates.
    origin: Point<Pixels>,
    gap: Option<usize>,
    autoscroll: Option<Task<()>>,
}

// A gap is counted in the original list. Removing a row above it shifts it up once.
fn insertion_slot(from: usize, gap: usize) -> Option<usize> {
    let to = gap - usize::from(gap > from);
    (to != from).then_some(to)
}

#[derive(Clone)]
pub(super) struct RuleEdit {
    index: usize,
    before: Option<Rule>,
}

impl RuleEdit {
    fn blank() -> Rule {
        Rule {
            enabled: true,
            patterns: "*".into(),
            ..Rule::default()
        }
    }

    fn insert(rules: &mut Vec<Rule>) -> Self {
        let index = rules.iter().position(fallback).unwrap_or(rules.len());
        rules.insert(index, Self::blank());
        Self {
            index,
            before: None,
        }
    }

    pub(super) fn cancel(self, rules: &mut Vec<Rule>) {
        if let Some(rule) = self.before {
            rules[self.index] = rule;
        } else {
            rules.remove(self.index);
        }
    }
}

fn fallback(rule: &Rule) -> bool {
    rule.extensions.trim().is_empty() && rule.patterns.split(';').any(|s| s.trim() == "*")
}
fn reorder(entries: &mut Vec<Rule>, from: usize, to: usize) {
    if from >= entries.len() || to >= entries.len() || from == to || fallback(&entries[from]) {
        return;
    }
    let rule = entries.remove(from);
    let end = entries.iter().position(fallback).unwrap_or(entries.len());
    entries.insert(to.min(end), rule);
}

fn normalize(entries: &mut [Rule]) {
    for r in entries.iter_mut() {
        r.target = r.target.trim().to_owned();
        r.patterns = r.patterns.trim().to_owned();
        r.name = r.name.trim().to_owned();
        r.extensions = extensions(&r.extensions).join(";");
    }
    entries.sort_by_key(fallback);
}
fn extensions(value: &str) -> Vec<String> {
    let mut result = vec![];
    for ext in value.split([';', ',', '，', '；', ' ']) {
        let item = ext
            .trim()
            .trim_start_matches("*.")
            .trim_start_matches('.')
            .to_lowercase();
        if !item.is_empty() && !result.contains(&item) {
            result.push(item);
        }
    }
    result
}
fn name(rule: &Rule) -> &str {
    if rule.name.trim().is_empty() {
        &rule.target
    } else {
        &rule.name
    }
}

fn valid(rule: &Rule) -> bool {
    !rule.invalid_target()
        && !rule.invalid_patterns()
        && rule.name.chars().count() <= 128
        && rule
            .extensions
            .split(';')
            .all(|s| !s.contains(['*', '?', '/', '\\']))
}

fn parse_import(bytes: &[u8]) -> Result<Rules, String> {
    let root: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| "无法读取规则文件，请选择 JSON 文件。")?;
    if !root.get("entries").is_some_and(serde_json::Value::is_array) {
        return Err("文件不含整理规则。".into());
    }
    let mut rules: Rules = serde_json::from_value(root).map_err(|_| "无法识别规则格式。")?;
    normalize(&mut rules.entries);
    if rules.entries.iter().any(|r| !valid(r)) {
        return Err("规则中有无效的目标名称或匹配条件。".into());
    }
    rules.startup = false;
    rules.realtime = false;
    for r in &mut rules.entries {
        r.automatic = false;
    }
    Ok(rules)
}

impl Editor {
    pub(super) fn import_rules(&mut self, path: &Path, w: &mut Window, cx: &mut Context<Self>) {
        let parsed = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| parse_import(&b));
        match parsed {
            Err(err) => self.report(err, true, cx),
            Ok(rules) => {
                self.replace_rules(rules, "规则已导入，自动收纳已关闭。", w, cx);
            }
        }
    }
    pub(super) fn export_rules(&mut self, path: &Path, w: &mut Window, cx: &mut Context<Self>) {
        if !self.validate_rules(w, cx) {
            return;
        }
        let result = serde_json::to_vec_pretty(&self.draft.rules)
            .map_err(io::Error::other)
            .and_then(|bytes| std::fs::File::create_new(path)?.write_all(&bytes));
        match result {
            Ok(()) => self.report("整理规则已导出。", false, cx),
            Err(err) => self.report(format!("无法导出，请选择新的文件名。{err}"), true, cx),
        }
    }
    fn replace_rules(
        &mut self,
        rules: Rules,
        message: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = None;
        self.set_text(Field::Exclude, rules.exclude.clone(), w, cx);
        self.draft.rules = rules;
        self.changed_with_undo(message, cx);
    }
    pub(super) fn stash(&mut self, cx: &App) {
        if let Some(i) = self.selected.as_ref().map(|edit| edit.index) {
            let rule = Rule {
                name: self.text(Field::RuleName, cx),
                patterns: self.text(Field::Patterns, cx),
                target: self.text(Field::Target, cx),
                extensions: extensions(&self.text(Field::Extensions, cx)).join(";"),
                ..self.draft.rules.entries[i].clone()
            };
            self.draft.rules.entries[i] = rule;
        }
    }
    pub(super) fn cancel_rule(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.selected.take() {
            edit.cancel(&mut self.draft.rules.entries);
            self.message.clear();
            cx.notify();
        }
    }
    pub(super) fn leave_rule(&mut self, cx: &mut Context<Self>) {
        self.cancel_rule(cx);
    }
    pub(super) fn select_rule(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(rule) = self.draft.rules.entries.get(i) {
            self.edit_rule(
                RuleEdit {
                    index: i,
                    before: Some(rule.clone()),
                },
                w,
                cx,
            );
        }
    }
    fn edit_rule(&mut self, edit: RuleEdit, w: &mut Window, cx: &mut Context<Self>) {
        let r = &self.draft.rules.entries[edit.index];
        self.selected = Some(edit);
        self.message.clear();
        for (field, value) in [
            (Field::RuleName, &r.name),
            (Field::Target, &r.target),
            (Field::Patterns, &r.patterns),
            (Field::Extensions, &r.extensions),
        ] {
            self.set_text(field, value.clone(), w, cx);
        }
        self.input(Field::RuleName)
            .update(cx, |f, cx| f.focus(w, cx));
        cx.notify();
    }
    pub(super) fn add_rule(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let edit = RuleEdit::insert(&mut self.draft.rules.entries);
        self.edit_rule(edit, w, cx);
    }
    pub(super) fn validate_rules(&mut self, win: &mut Window, cx: &mut Context<Self>) -> bool {
        self.stash(cx);
        self.draft.rules.exclude = self.text(Field::Exclude, cx);
        let active = self.selected.as_ref().map(|edit| edit.index);
        if let Some(i) = active
            .filter(|i| !valid(&self.draft.rules.entries[*i]))
            .or_else(|| self.draft.rules.entries.iter().position(|r| !valid(r)))
        {
            if active != Some(i) {
                self.show(Page::Organize, win, cx);
                self.select_rule(i, win, cx);
            }
            self.report(
                "请填写有效名称、目标盒子和文件名条件。扩展名无需通配符。",
                true,
                cx,
            );
            return false;
        }
        self.selected = None;
        normalize(&mut self.draft.rules.entries);
        true
    }

    fn rule_form(&self, i: usize, p: Palette, cx: &Context<Self>) -> Div {
        let rule = &self.draft.rules.entries[i];
        let sample = self.text(Field::Sample, cx);
        let preview = if sample.is_empty() {
            "输入文件名，可检查首条命中的规则。".to_owned()
        } else {
            let folder = sample.ends_with(['/', '\\']);
            let sample = sample.trim_end_matches(['/', '\\']);
            let mut rules = self.draft.rules.clone();
            normalize(&mut rules.entries);
            rules.matching(sample, folder).map_or_else(
                || "无匹配规则".to_owned(),
                |r| format!("{}  →  {}", name(r), r.target),
            )
        };
        let field = |id: Field, label: &'static str| {
            row()
                .gap(px(16.))
                .min_h(px(44.))
                .child(div().w(px(92.)).child(label))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(self.input(id)).aria_label(label)),
                )
        };
        let selected = extensions(&self.text(Field::Extensions, cx));
        column()
            .child(first_section("匹配条件", p))
            .child(field(Field::RuleName, "规则名称"))
            .child(field(Field::Patterns, "文件名"))
            .child(
                sub(
                    "用分号分隔多个条件。* 匹配任意字符，? 匹配单个字符，<dir> 匹配文件夹。",
                    p,
                )
                .ml(px(108.)),
            )
            .child(field(Field::Extensions, "扩展名"))
            .child(
                row().flex_wrap().ml(px(108.)).gap(px(5.)).children(
                    [
                        "pdf", "docx", "xlsx", "pptx", "md", "txt", "jpg", "png", "zip", "7z",
                        "lnk", "url",
                    ]
                    .into_iter()
                    .map(|ext| {
                        let active = selected.iter().any(|s| s == ext);
                        Button::new(ext)
                            .small()
                            .ghost()
                            .rounded(px(7.))
                            .when(active, |b| b.bg(rgb(p.hover)).text_color(rgb(p.blue)))
                            .label(ext)
                            .on_click(cx.listener(move |e, _, w, cx| {
                                let mut next = extensions(&e.text(Field::Extensions, cx));
                                if active {
                                    next.retain(|s| s != ext);
                                } else {
                                    next.push(ext.to_owned());
                                }
                                e.set_text(Field::Extensions, next.join(";"), w, cx);
                                e.stash(cx);
                                cx.notify();
                            }))
                    }),
                ),
            )
            .child(
                field(Field::Target, "目标盒子").when(!self.targets.is_empty(), |r| {
                    r.child(self.menu_button("targets", "已有盒子", Menu::Target, cx))
                }),
            )
            .child(self.setting("启用规则", "", p).child(
                switch("enabled", "启用规则", rule.enabled, p).on_change(cx.listener(
                    move |e, v: &bool, _, cx| {
                        e.draft.rules.entries[i].enabled = *v;
                        cx.notify();
                    },
                )),
            ))
            .child(
                self.setting("允许自动收纳", "仅启用启动收纳或实时收纳后生效。", p)
                    .child(
                        switch("automatic", "允许自动收纳", rule.automatic, p).on_change(
                            cx.listener(move |e, v: &bool, _, cx| {
                                e.draft.rules.entries[i].automatic = *v;
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(section("实时匹配预览", p))
            .child(field(Field::Sample, "测试文件名"))
            .child(sub(preview, p).ml(px(108.)).text_color(rgb(p.blue)))
    }
    pub(super) fn rule_actions(&self, p: Palette, cx: &Context<Self>) -> Div {
        toolbar()
            .when(
                self.selected
                    .as_ref()
                    .is_some_and(|edit| edit.before.is_some()),
                |row| {
                    row.child(
                        pill("remove-rule", "删除规则", p)
                            .text_color(rgb(p.red))
                            .on_click(cx.listener(|e, _, _, cx| {
                                if let Some(edit) = e.selected.take() {
                                    e.draft.rules.entries.remove(edit.index);
                                    e.changed_with_undo("规则已删除。", cx);
                                }
                            })),
                    )
                },
            )
            .child(
                pill("cancel-rule", "取消", p).on_click(cx.listener(|e, _, _, cx| {
                    e.cancel_rule(cx);
                })),
            )
            .child(
                primary("finish-rule", "完成", p).on_click(cx.listener(|e, _, w, cx| {
                    if e.validate_rules(w, cx) {
                        e.message.clear();
                        e.changed(cx);
                    }
                })),
            )
    }

    pub(super) fn rule_toolbar(&self, p: Palette, cx: &Context<Self>) -> Div {
        toolbar()
            .child(
                pill("add-rule", "新增规则", p)
                    .on_click(cx.listener(|e, _, w, cx| e.add_rule(w, cx))),
            )
            .child(
                pill("import-rules", "导入", p)
                    .disabled(!self.hosted)
                    .on_click(cx.listener(|e, _, w, cx| e.pick(Pick::ImportRules, w, cx))),
            )
            .child(
                pill("export-rules", "导出", p)
                    .disabled(!self.hosted)
                    .on_click(cx.listener(|e, _, w, cx| e.pick(Pick::ExportRules, w, cx))),
            )
            .child(
                pill("default-rules", "恢复默认", p).on_click(cx.listener(|e, _, w, cx| {
                    e.replace_rules(Rules::default(), "已恢复默认整理规则。", w, cx);
                })),
            )
    }
    fn start_sort(
        &mut self,
        from: usize,
        grab: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scroll = &self.scrolls[self.scroll_id()];
        let grip = w.mouse_position() - grab;
        self.sorting = Some(Reordering {
            from,
            origin: point(grip.x, grip.y - px(ROW * from as f32) - scroll.offset().y),
            gap: None,
            autoscroll: None,
        });
        self.track_sort(w, cx, 0.);
        cx.notify();
    }

    fn track_sort(&mut self, w: &mut Window, cx: &mut Context<Self>, elapsed: f32) {
        let scroll = &self.scrolls[self.scroll_id()];
        let Some(state) = self.sorting.as_mut() else {
            return;
        };
        let pointer = w.mouse_position();
        let view = scroll.bounds();
        let rules = &self.draft.rules.entries;
        let end = rules.iter().position(fallback).unwrap_or(rules.len());
        let y = f32::from(pointer.y - state.origin.y - scroll.offset().y);
        let inside = pointer.x >= state.origin.x
            && pointer.x < view.right() - (state.origin.x - view.left())
            && pointer.y >= view.top()
            && pointer.y < view.bottom()
            && y >= 0.
            && y < ROW * rules.len() as f32;
        let edge = 32.;
        let top = f32::from(pointer.y - view.top());
        let bottom = f32::from(view.bottom() - pointer.y);
        let speed = if !inside {
            0.
        } else if top < edge && y > edge {
            1. - top / edge
        } else if bottom < edge && y < ROW * end as f32 {
            bottom / edge - 1.
        } else {
            0.
        };
        // Keep moving while the pointer rests at an edge. Own the timer with
        // this drag, so leaving the edge, Escape and drop all stop it at once.
        let limit = -scroll.max_offset().y;
        let offset = scroll.offset();
        let next = (offset.y + px(620. * speed * elapsed)).clamp(limit, px(0.));
        if next != offset.y {
            scroll.set_offset(point(offset.x, next));
            cx.notify();
        }
        if (speed < 0. && next > limit) || (speed > 0. && next < px(0.)) {
            if state.autoscroll.is_none() {
                state.autoscroll = Some(cx.spawn_in(w, async move |editor, cx| {
                    use std::time::{Duration, Instant};
                    let mut last = Instant::now();
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                        let now = Instant::now();
                        let elapsed = (now - last).as_secs_f32().min(0.05);
                        last = now;
                        let running = editor.update_in(cx, |e, w, cx| {
                            if !cx.has_active_drag() || e.sorting.is_none() {
                                return false;
                            }
                            e.track_sort(w, cx, elapsed);
                            e.sorting.as_ref().is_some_and(|s| s.autoscroll.is_some())
                        });
                        if !matches!(running, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        } else {
            state.autoscroll = None;
        }
        let y = y + f32::from(offset.y - next);
        let gap = inside
            .then(|| ((y / ROW).round() as usize).min(end))
            .filter(|gap| insertion_slot(state.from, *gap).is_some());
        if state.gap != gap {
            state.gap = gap;
            cx.notify();
        }
    }

    fn drop_rule(&mut self, drag: &RuleDrag, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.sorting.take()
            && state.from == drag.0
            && let Some(to) = state.gap.and_then(|gap| insertion_slot(state.from, gap))
        {
            reorder(&mut self.draft.rules.entries, state.from, to);
            self.changed(cx);
        }
        cx.notify();
    }

    pub(super) fn organize(&self, p: Palette, cx: &Context<Self>) -> Div {
        if let Some(edit) = &self.selected {
            return self.rule_form(edit.index, p, cx);
        }
        let rules = &self.draft.rules;
        let moving = self.sorting.as_ref().map(|state| state.from);
        let insertion = self.sorting.as_ref().and_then(|state| state.gap);
        let rows = column()
            .relative()
            .id("rule-rows")
            .on_drag_move(
                cx.listener(|e, _: &DragMoveEvent<RuleDrag>, w, cx| e.track_sort(w, cx, 0.)),
            )
            .on_drop(cx.listener(Self::drop_rule))
            .children(rules.entries.iter().enumerate().map(|(i, r)| {
                let values = [
                    name(r),
                    &r.patterns,
                    if r.extensions.is_empty() {
                        "不限"
                    } else {
                        &r.extensions
                    },
                    &r.target,
                ];
                let grip = row()
                    .id(("grip", i))
                    .w(px(HANDLE))
                    .h_full()
                    .justify_center()
                    .flex_shrink_0()
                    .when(!fallback(r), |d| {
                        let editor = cx.entity();
                        d.cursor(CursorStyle::OpenHand)
                            .hover(move |s| s.rounded(px(8.)).bg(rgb(p.selected)))
                            .child(icon("grip-vertical", 16.).text_color(rgb(p.sub)))
                            .on_drag(RuleDrag(i), move |drag, grab, w, cx| {
                                let label = editor.update(cx, |e, cx| {
                                    e.start_sort(drag.0, grab, w, cx);
                                    name(&e.draft.rules.entries[drag.0]).to_owned()
                                });
                                cx.new(|_| Preview {
                                    label,
                                    palette: p,
                                    grab,
                                })
                            })
                    });
                row()
                    .id(("rule", i))
                    .h(px(ROW))
                    .flex_shrink_0()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(rgb(p.line))
                    .when(moving.is_none(), |d| d.hover(move |s| s.bg(rgb(p.hover))))
                    .when(moving == Some(i), |d| d.opacity(0.42))
                    .child(grip)
                    .child(
                        div().w(px(40.)).child(
                            switch(("use", i), "启用规则", r.enabled, p)
                                .small()
                                .on_change(cx.listener(move |e, v: &bool, _, cx| {
                                    e.draft.rules.entries[i].enabled = *v;
                                    e.changed(cx);
                                })),
                        ),
                    )
                    .child(
                        row()
                            .id(("edit-row", i))
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.))
                            .h_full()
                            .children(values.map(|s| ellipsis(s.to_owned()).flex_1()))
                            .on_click(cx.listener(move |e, event: &ClickEvent, w, cx| {
                                if event.click_count() == 2 {
                                    e.select_rule(i, w, cx);
                                }
                            })),
                    )
                    .child(
                        Button::new(("edit", i))
                            .ghost()
                            .small()
                            .w(px(56.))
                            .label("编辑")
                            .on_click(cx.listener(move |e, _, w, cx| e.select_rule(i, w, cx))),
                    )
            }))
            .when_some(insertion, |d, gap| {
                d.child(
                    row()
                        .absolute()
                        .top(px(ROW * gap as f32 - 3.))
                        .w_full()
                        .h(px(6.))
                        .child(div().size(px(6.)).rounded_full().bg(rgb(p.blue)))
                        .child(div().flex_1().h(px(2.)).rounded_full().bg(rgb(p.blue))),
                )
            });
        let list = column()
            .child(
                row()
                    .h(px(35.))
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(rgb(p.sub))
                    .pl(px(HANDLE + 8.))
                    .child(div().w(px(40.)).child("启用"))
                    .children(
                        ["规则名称", "文件名", "扩展名", "目标盒子"]
                            .map(|label| div().flex_1().child(label)),
                    )
                    .child(div().w(px(56.))),
            )
            .child(rows);
        column()
            .child(self.highlight("规则列表", first_section("规则列表", p), p))
            .child(list)
            .child(sub("按列表顺序匹配，兜底规则固定在末尾。", p).my(px(9.)))
            .child(self.operation(
                "收纳桌面文件",
                "逐项核对后移入普通盒的真实目录。",
                "预览收纳",
                Management::Organize,
                cx,
            ))
            .child(
                self.setting("文件操作", "与布局撤销分开记录。", p)
                    .child(
                        pill("last-report", "查看上次操作明细", p)
                            .disabled(self.saving || !self.hosted)
                            .on_click(
                                cx.listener(|e, _, _, cx| e.request(Management::LastReport, cx)),
                            ),
                    )
                    .child(
                        pill("undo-files", "撤销文件操作", p)
                            .disabled(self.saving || !self.hosted)
                            .on_click(
                                cx.listener(|e, _, _, cx| e.request(Management::UndoFiles, cx)),
                            ),
                    ),
            )
            .child(section("自动收纳", p))
            .child(self.flag(
                "启动时收纳",
                "仅处理已允许自动收纳的规则。",
                self.draft.rules.startup,
                |s| &mut s.rules.startup,
                cx,
            ))
            .child(self.flag(
                "新增文件实时收纳",
                "",
                self.draft.rules.realtime,
                |s| &mut s.rules.realtime,
                cx,
            ))
            .child(self.flag(
                "改名后重新整理",
                "",
                self.draft.rules.rename,
                |s| &mut s.rules.rename,
                cx,
            ))
            .child(self.flag(
                "整理隐藏文件",
                "",
                self.draft.rules.hidden,
                |s| &mut s.rules.hidden,
                cx,
            ))
            .child(self.flag(
                "将文件夹快捷方式视为目录",
                "仅移动快捷方式本身。",
                self.draft.rules.folder_shortcuts,
                |s| &mut s.rules.folder_shortcuts,
                cx,
            ))
            .child(
                self.setting("全局排除", "用分号分隔文件名通配符。", p)
                    .child(
                        div()
                            .w(px(260.))
                            .child(Input::new(self.input(Field::Exclude)).aria_label("全局排除")),
                    ),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::{RuleEdit, Rules, insertion_slot, parse_import, reorder};

    #[test]
    fn dragging_across_an_item_uses_the_highlighted_gap_in_both_directions() {
        let initial = Rules::default().entries;
        let end = initial.len() - 1;
        for from in 0..end {
            for gap in 0..=end {
                let mut rules = initial.clone();
                if let Some(to) = insertion_slot(from, gap) {
                    reorder(&mut rules, from, to);
                }
                let mut expected = initial.iter().collect::<Vec<_>>();
                expected.insert(gap, &initial[from]);
                expected.remove(from + usize::from(from >= gap));
                assert!(rules.iter().eq(expected));
                assert_eq!(rules.last(), initial.last());
            }
        }
    }

    #[test]
    fn cancelling_rule_edits_keeps_prior_changes_and_removes_new_rows() {
        let mut rules = Rules::default().entries;
        rules[1].name = "上次已完成的修改".into();
        let expected = rules.clone();
        let adding = RuleEdit::insert(&mut rules);
        rules[adding.index].patterns = "合同*".into();
        adding.cancel(&mut rules);
        assert_eq!(rules, expected);
        let editing = RuleEdit {
            index: 1,
            before: Some(rules[1].clone()),
        };
        rules[1].target.clear();
        rules[1].automatic = true;
        editing.cancel(&mut rules);
        assert_eq!(rules, expected);
    }

    #[test]
    fn imported_rules_preview_without_enabling_automatic_moves() {
        let json = r#"{
            "startup":true, "realtime":true, "exclude":"草稿*",
            "entries":[
                {"enabled":true,"target":"其它","patterns":"*","automatic":true},
                {"enabled":true,"target":"合同","patterns":"*合同?*","extensions":"PDF, .docx;pdf","automatic":true},
                {"enabled":true,"target":"旧版文档","patterns":"*.pdf"}
            ]
        }"#;
        let mut rules = parse_import(json.as_bytes()).unwrap();
        assert!(!rules.startup && !rules.realtime && !rules.entries.iter().any(|r| r.automatic));
        assert_eq!(rules.matching("合同甲.PDF", false).unwrap().target, "合同");
        assert!(rules.matching("草稿合同甲.pdf", false).is_none());
        assert_eq!(rules.matching("合同甲.jpg", false).unwrap().target, "其它");
        reorder(&mut rules.entries, 1, 0);
        assert_eq!(
            rules.matching("合同甲.pdf", false).unwrap().target,
            "旧版文档"
        );
        reorder(&mut rules.entries, 2, 0);
        assert_eq!(rules.matching("合同甲.docx", false).unwrap().target, "合同");
    }

    #[test]
    fn malformed_import_does_not_become_the_default_rules() {
        assert!(parse_import(br#"{"settings":{}}"#).is_err());
        assert!(parse_import(br#"{"entries":[{"enabled":true}]}"#).is_err());
    }
}
