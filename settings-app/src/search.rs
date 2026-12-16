use super::*;
use layout::{PAGES, Palette, column, ellipsis, icon, row, sub};
use std::{cell::Cell, rc::Rc, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Page(Page),
    Style(StylePage),
    Folder,
    Mapping,
}

impl Target {
    fn page(self) -> Page {
        match self {
            Self::Page(page) => page,
            Self::Style(_) => Page::Style,
            Self::Folder | Self::Mapping => Page::Interaction,
        }
    }

    fn context(self) -> &'static str {
        match self {
            Self::Page(page) => PAGES[page as usize].1,
            Self::Style(StylePage::Box) => "外观 › 盒子",
            Self::Style(StylePage::Icons) => "外观 › 图标与文字",
            Self::Style(StylePage::Title) => "外观 › 标题与标签",
            Self::Folder => "交互 › 文件夹",
            Self::Mapping => "交互 › 映射盒子",
        }
    }
}

#[derive(Clone, Copy)]
struct Hit {
    target: Target,
    label: &'static str,
}

use Target::{Folder, Mapping, Page as Panel, Style as Tab};

// Each label names the actual row. Aliases cover the words used on its controls.
const SETTINGS: &[(Target, &str, &str)] = &[
    (
        Panel(Page::General),
        "登录时启动 PomDesk",
        "系统 开机自启 自动启动 登录启动路径 更新启动路径",
    ),
    (
        Panel(Page::General),
        "将 pomdesk-cli 添加到 PATH",
        "系统 命令行 环境变量 终端 Agent",
    ),
    (
        Panel(Page::General),
        "设置中心主题",
        "浅色 深色 暗色 跟随系统",
    ),
    (Panel(Page::General), "绘制方式", "渲染 硬件加速 软件"),
    (Panel(Page::General), "显示隐藏文件", ""),
    (
        Panel(Page::General),
        "收纳根目录",
        "保存路径 收纳目录 PomDeskFiles",
    ),
    (Tab(StylePage::Box), "背景模糊", "毛玻璃 高斯模糊"),
    (Tab(StylePage::Box), "背景透明度", "背景不透明度"),
    (Tab(StylePage::Box), "圆角半径", ""),
    (Tab(StylePage::Box), "显示边框", ""),
    (Tab(StylePage::Box), "背景图片", "壁纸"),
    (Tab(StylePage::Box), "盒子透明度", "整个盒子 整盒透明度"),
    (Tab(StylePage::Box), "鼠标悬停时完全可见", ""),
    (Tab(StylePage::Box), "背景底色", "背景颜色"),
    (Tab(StylePage::Box), "边框透明度", ""),
    (Tab(StylePage::Icons), "图标大小", "图标尺寸 图标与文字"),
    (Tab(StylePage::Icons), "显示文件名", ""),
    (Tab(StylePage::Icons), "文件名字体", "文件名称字体"),
    (Tab(StylePage::Icons), "文件名字号", "文件名大小"),
    (Tab(StylePage::Icons), "文件名颜色", ""),
    (Tab(StylePage::Icons), "文件名阴影", ""),
    (Tab(StylePage::Title), "显示标题", "标题与标签"),
    (Tab(StylePage::Title), "标题位置", "标题方向"),
    (Tab(StylePage::Title), "标题对齐", "标题居中"),
    (Tab(StylePage::Title), "映射标题显示文件夹图标", "目录图标"),
    (Tab(StylePage::Title), "标题字体", ""),
    (Tab(StylePage::Title), "标题字号", "标题大小"),
    (Tab(StylePage::Title), "标题颜色", ""),
    (Tab(StylePage::Title), "标题阴影", ""),
    (Tab(StylePage::Title), "标签位置", "标签方向 页签位置"),
    (Tab(StylePage::Title), "标签对齐", "标签居中 页签对齐"),
    (Tab(StylePage::Title), "标签字体", "页签字体"),
    (Tab(StylePage::Title), "标签字号", "页签字号"),
    (Tab(StylePage::Title), "标签颜色", "页签颜色"),
    (Tab(StylePage::Title), "标签阴影", "页签阴影"),
    (Panel(Page::Interaction), "锁定位置和大小", "锁定盒子"),
    (Panel(Page::Interaction), "悬停展开已收起的盒子", "自动折叠"),
    (Folder, "在盒子内浏览子文件夹", "进入目录"),
    (Mapping, "按规则显示分类标签", "映射文件夹"),
    (Mapping, "隐藏空分类", ""),
    (Panel(Page::Interaction), "拖动和调整大小时吸附", "对齐辅助"),
    (
        Panel(Page::Interaction),
        "双击桌面空白处隐藏或显示图标和盒子",
        "桌面图标 隐藏图标 隐藏盒子 恢复图标 恢复盒子",
    ),
    (Panel(Page::Interaction), "播放动画", "动效"),
    (
        Panel(Page::Interaction),
        "临时置顶桌面",
        "桌面快捷键 热键 设置快捷键",
    ),
    (
        Panel(Page::Manage),
        "盒子列表",
        "新建盒子 独立盒子 打开所在文件夹 映射文件夹 重命名 重新连接 修改映射路径 修改路径 解散 复制主题 跟随全局 重置 恢复默认设置",
    ),
    (
        Panel(Page::Manage),
        "整理盒子外的图标（不执行收纳）",
        "排列桌面图标 整理桌面图标",
    ),
    (Panel(Page::Manage), "撤销上次布局更改", "布局撤销 撤销布局"),
    (
        Panel(Page::Organize),
        "规则列表",
        "规则排序 调序 优先级 目标盒子 扩展名 文件名 新增规则 导入规则 导出规则 恢复默认规则",
    ),
    (Panel(Page::Organize), "收纳桌面文件", "预览收纳 自动整理"),
    (
        Panel(Page::Organize),
        "文件操作",
        "撤销文件操作 查看上次操作明细",
    ),
    (Panel(Page::Organize), "启动时收纳", "自动收纳"),
    (Panel(Page::Organize), "新增文件实时收纳", "自动收纳"),
    (Panel(Page::Organize), "改名后重新整理", "重命名 自动收纳"),
    (Panel(Page::Organize), "整理隐藏文件", ""),
    (Panel(Page::Organize), "将文件夹快捷方式视为目录", ""),
    (Panel(Page::Organize), "全局排除", "通配符 排除文件"),
    (Panel(Page::Backups), "备份目录", "备份路径 自动备份"),
    (Panel(Page::Backups), "保留天数", "自动备份"),
    (Panel(Page::Backups), "配置文件", "导入配置 导出配置"),
    (
        Panel(Page::Backups),
        "历史备份",
        "立即备份 刷新 预览恢复 删除备份 显示器 布局 恢复点",
    ),
    (Panel(Page::Extensions), "最近使用盒子", "最近项目"),
    (
        Panel(Page::Extensions),
        "文本盒子与提醒",
        "新建文本盒子 笔记",
    ),
    (Panel(Page::About), "PomDesk", "版本"),
    (Panel(Page::About), "检查更新", ""),
    (Panel(Page::About), "从本地更新", "选择更新包"),
];

fn matches(query: &str) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut hits = vec![];
    for &(target, label, terms) in SETTINGS {
        let title = label.to_lowercase();
        let context = PAGES[target.page() as usize].1;
        let keywords = terms.to_lowercase();
        if query
            .split_whitespace()
            .all(|word| title.contains(word) || keywords.contains(word) || context.contains(word))
        {
            let rank = if title == query {
                0
            } else if title.starts_with(&query) {
                1
            } else if title.contains(&query) {
                2
            } else {
                3
            };
            hits.push((rank, Hit { target, label }));
        }
    }
    hits.sort_by_key(|pair| pair.0);
    hits.into_iter().map(|(_, hit)| hit).collect()
}

struct Highlight {
    label: &'static str,
    reveal: Rc<Cell<bool>>,
    _expiry: Task<()>,
}

#[derive(Default)]
pub(super) struct Search {
    pub(super) query: String,
    hits: Vec<Hit>,
    index: usize,
    scroll: ScrollHandle,
    highlight: Option<Highlight>,
}

impl Search {
    pub(super) fn sync(&mut self, query: String) {
        if query == self.query {
            return;
        }
        self.hits = matches(&query);
        self.query = query;
        self.index = 0;
        self.scroll.set_offset(Point::default());
        self.clear_highlight();
    }

    pub(super) fn clear_highlight(&mut self) {
        self.highlight = None;
    }
}

impl Editor {
    pub(super) fn highlight(&self, label: &'static str, row: Div, p: Palette) -> Div {
        let Some(h) = self.search.highlight.as_ref().filter(|h| h.label == label) else {
            return row;
        };
        let reveal = Rc::clone(&h.reveal);
        let scroll = self.scrolls[self.scroll_id()].clone();
        // Measure the actual row once, after layout. The tab may have just been
        // created, and a later manual scroll must not snap back to this match.
        row.relative()
            .when(reveal.get(), |row| {
                row.child(
                    canvas(
                        move |bounds, win, cx| {
                            if !reveal.replace(false) {
                                return;
                            }
                            let view = scroll.bounds();
                            let margin = px(12.);
                            if bounds.top() < view.top() || bounds.bottom() + margin > view.bottom()
                            {
                                let offset = scroll.offset();
                                let y = (offset.y + view.top() + margin - bounds.top())
                                    .clamp(-scroll.max_offset().y, px(0.));
                                scroll.set_offset(point(offset.x, y));
                                win.defer(cx, |w, _| w.refresh());
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .mx(px(-8.))
            .px(px(8.))
            .rounded(px(8.))
            .bg(rgba((p.blue << 8) | if self.dark { 0x32 } else { 0x1c }))
    }

    pub(super) fn setting(
        &self,
        label: &'static str,
        hint: impl Into<SharedString>,
        p: Palette,
    ) -> Div {
        self.highlight(label, layout::setting(label, hint, p), p)
    }

    fn open_hit(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.search.hits.get(index).copied() else {
            return;
        };
        if self.saving {
            return;
        }
        self.search.index = index;
        self.scope = match hit.target {
            Folder | Mapping => {
                let valid = |id| {
                    self.info(id).kind == BoxKind::Mapped
                        || (hit.target == Folder && self.info(id).kind == BoxKind::Storage)
                };
                let id = self
                    .scope
                    .filter(|id| valid(*id))
                    .or_else(|| self.boxes.iter().find(|b| valid(b.0)).map(|b| b.0));
                if id.is_none() {
                    self.show(Page::Manage, w, cx);
                    self.report("请先创建对应的文件夹盒子。", false, cx);
                    return;
                }
                id
            }
            Tab(tab) => {
                self.style_page = tab;
                None
            }
            _ => None,
        };
        self.show(hit.target.page(), w, cx);
        let label = match hit.label {
            "边框透明度" if !self.draft.defaults.border => "显示边框",
            _ => hit.label,
        };
        let expiry = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |e, cx| {
                e.search.clear_highlight();
                cx.notify();
            });
        });
        self.search.highlight = Some(Highlight {
            label,
            reveal: Rc::new(Cell::new(true)),
            _expiry: expiry,
        });
        self.input(Field::Search).update(cx, |f, cx| f.focus(w, cx));
        cx.notify();
    }

    pub(super) fn search_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recording
            || self.dialog.is_some()
            || self.menu.is_some()
            || self.box_popup.is_some()
            || self.fields.iter().any(|f| f.read(cx).is_composing())
        {
            return;
        }
        let key = event.keystroke.key.as_str();
        if self.sorting.is_some() {
            if key == "escape" {
                self.sorting = None;
                cx.stop_active_drag(w);
                cx.notify();
            }
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let input = self.input(Field::Search);
        let count = self.search.hits.len();
        if modifiers.control && key == "f" {
            input.update(cx, |f, cx| {
                f.focus(w, cx);
                f.select_all(w, cx);
            });
        } else if input.read(cx).focus_handle(cx).is_focused(w) && !modifiers.modified() {
            match key {
                "escape" => {
                    self.set_text(Field::Search, String::new(), w, cx);
                    w.focus(&self.focus, cx);
                }
                "up" | "down" if count > 0 => {
                    self.search.index = if key == "up" {
                        self.search.index.saturating_sub(1)
                    } else {
                        (self.search.index + 1).min(count - 1)
                    };
                    self.search.scroll.scroll_to_item(self.search.index);
                }
                "enter" if count > 0 => self.open_hit(self.search.index, w, cx),
                _ => return,
            }
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn results(&self, p: Palette, cx: &Context<Self>) -> Div {
        if self.search.hits.is_empty() {
            return column()
                .pl(px(10.))
                .mt(px(22.))
                .child(sub("没有匹配的设置", p));
        }
        column()
            .flex_1()
            .min_h_0()
            .child(
                sub(format!("搜索结果  {}", self.search.hits.len()), p)
                    .mt(px(20.))
                    .mb(px(7.))
                    .pl(px(10.)),
            )
            .child(
                column()
                    .id("search-results")
                    .flex_1()
                    .min_h_0()
                    .pb(px(8.))
                    .track_scroll(&self.search.scroll)
                    .overflow_y_scroll()
                    .children(self.search.hits.iter().enumerate().map(|(i, hit)| {
                        let active = self.search.index == i;
                        row()
                            .id(("result", i))
                            .h(px(54.))
                            .flex_shrink_0()
                            .gap(px(10.))
                            .px(px(10.))
                            .rounded(px(10.))
                            .cursor_pointer()
                            .when(active, |r| r.bg(rgb(p.selected)))
                            .when(!active, |r| r.hover(move |s| s.bg(rgb(p.hover))))
                            .child(
                                icon(PAGES[hit.target.page() as usize].2, 16.)
                                    .text_color(rgb(p.text)),
                            )
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .child(ellipsis(hit.label).text_size(px(13.5)))
                                    .child(
                                        ellipsis(hit.target.context())
                                            .text_size(px(12.))
                                            .line_height(px(18.))
                                            .text_color(rgb(p.sub)),
                                    ),
                            )
                            .on_click(cx.listener(move |e, _, w, cx| e.open_hit(i, w, cx)))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Mapping, StylePage, Tab, matches};

    #[test]
    fn search_returns_real_rows_in_the_matching_tab() {
        let hits = matches("字体");
        assert_eq!(
            hits.iter().map(|h| h.label).collect::<Vec<_>>(),
            ["文件名字体", "标题字体", "标签字体"]
        );
        assert!(hits[0].target == Tab(StylePage::Icons));
        assert!(hits[2].target == Tab(StylePage::Title));
        assert_eq!(matches("外观 文件名 字体")[0].label, "文件名字体");
        assert_eq!(matches("path")[0].label, "将 pomdesk-cli 添加到 PATH");
        assert_eq!(matches("pomdesk")[0].label, "PomDesk");
        assert_eq!(matches("快捷键")[0].label, "临时置顶桌面");
        assert!(matches("隐藏空分类")[0].target == Mapping);
    }
}
