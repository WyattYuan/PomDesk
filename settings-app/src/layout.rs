use super::*;
use gpui_kit::component::scroll::{
    ScrollableElement, Scrollbar, ScrollbarMode, ScrollbarThumbStyle, ScrollbarTrackStyle,
};

const SIDEBAR: f32 = 224.;
const PANEL_BORDER: f32 = 1.;
const CONTENT_MAX: f32 = 860.;
const TITLE_GAP: f32 = 24.;
const GROUP_HEIGHT: f32 = 36.;

pub(super) fn page_padding(width: f32) -> f32 {
    let inset = ((width - 800.) * 0.17 + 26.).clamp(26., 100.);
    inset.max((width - SIDEBAR - PANEL_BORDER - CONTENT_MAX) / 2.)
}

fn panel_scrollbar(handle: &ScrollHandle, p: Palette, id: usize) -> Div {
    let track = |s: ScrollbarTrackStyle| {
        s.width(px(16.))
            .bg(transparent_black())
            .border_color(transparent_black())
    };
    let thumb = |s: ScrollbarThumbStyle, width: f32, alpha: u32| {
        s.width(px(width))
            .inset(px(5.))
            .radius(px(4.))
            .bg(rgba((p.text << 8) | alpha))
    };
    div().absolute().inset_0().child(
        Scrollbar::vertical(handle)
            .id(("page-scrollbar", id))
            .viewport_from_layout()
            .mode(ScrollbarMode::Hover)
            .styles(|s| {
                s.track(track)
                    .track_hover(track)
                    .track_active(track)
                    .thumb(|s| thumb(s, 4., 0x56))
                    .thumb_hover(|s| thumb(s, 8., 0x85))
                    .thumb_active(|s| thumb(s, 8., 0xa3))
            }),
    )
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub panel: u32,
    pub button: Option<u32>,
    pub text: u32,
    pub sub: u32,
    pub line: u32,
    pub border: u32,
    pub hover: u32,
    pub blue: u32,
    pub red: u32,
    chrome: u32,
    pub selected: u32,
}

impl Editor {
    pub(super) fn palette(&self) -> Palette {
        if self.dark {
            Palette {
                panel: 0x111111,
                button: Some(0x1d1d1d),
                text: 0xeeeeee,
                sub: 0xa2a2a2,
                line: 0x252525,
                border: 0x3b3d3f,
                hover: 0x212224,
                blue: 0x349aff,
                red: 0xff8d86,
                chrome: 0x15181bf7,
                selected: 0x282a2c,
            }
        } else {
            Palette {
                panel: 0xffffff,
                button: None,
                text: 0x202123,
                sub: 0x737479,
                line: 0xe9e9ea,
                border: 0xe4e4e5,
                hover: 0xf3f3f4,
                blue: 0x0b8cff,
                red: 0xb7332e,
                chrome: 0xf4f7f9e5,
                selected: 0xe8e9ea,
            }
        }
    }
}

pub(super) fn row() -> Div {
    div().flex().flex_row().items_center()
}
pub(super) fn column() -> Div {
    div().flex().flex_col()
}
pub(super) fn icon(name: &str, dim: f32) -> Svg {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(dim))
        .flex_shrink_0()
}
pub(super) fn ellipsis(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text.into())
}
pub(super) fn sub(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .text_size(px(12.5))
        .line_height(px(19.))
        .text_color(rgb(p.sub))
        .child(text.into())
}
pub(super) fn group_line(p: Palette) -> Div {
    row()
        .flex_shrink_0()
        .items_start()
        .h(px(GROUP_HEIGHT))
        .border_b_1()
        .border_color(rgb(p.line))
}
pub(super) fn first_section(title: &'static str, p: Palette) -> Div {
    group_line(p).child(
        div()
            .text_size(px(15.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title),
    )
}
pub(super) fn section(title: &'static str, p: Palette) -> Div {
    first_section(title, p).mt(px(TITLE_GAP))
}
pub(super) fn toolbar() -> Div {
    row().flex_shrink_0().gap(px(9.))
}
pub(super) fn line(p: Palette) -> Div {
    row()
        .min_h(px(49.))
        .flex_shrink_0()
        .border_b_1()
        .border_color(rgb(p.line))
        .gap(px(12.))
        .py(px(8.))
}
pub(super) fn setting(label: &'static str, hint: impl Into<SharedString>, p: Palette) -> Div {
    let hint = hint.into();
    line(p).when(!hint.is_empty(), |r| r.min_h(px(65.))).child(
        column()
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .child(label)
            .when(!hint.is_empty(), |c| c.child(sub(hint, p))),
    )
}
fn button_base(id: impl Into<ElementId>, p: Palette) -> Button {
    let b = Button::new(id).ghost().text_color(rgb(p.text));
    match p.button {
        Some(fill) => b
            .h(px(28.))
            .px(px(10.))
            .rounded(px(10.))
            .bg(rgb(fill))
            .active(|s| s.bg(rgb(0x343434))),
        None => b
            .h(px(31.))
            .px(px(10.))
            .rounded(px(9.))
            .border_1()
            .border_color(rgb(p.border)),
    }
}
pub(super) fn pill(id: impl Into<ElementId>, text: impl Into<SharedString>, p: Palette) -> Button {
    button_base(id, p)
        .when(p.button.is_none(), |b| b.px(px(13.)).rounded(px(19.)))
        .label(text.into())
}
pub(super) fn primary(id: impl Into<ElementId>, text: &'static str, p: Palette) -> Button {
    Button::new(id)
        .ghost()
        .px(px(14.))
        .h(px(31.))
        .rounded(px(19.))
        .bg(rgb(p.text))
        .text_color(rgb(p.panel))
        .label(text)
}
pub(super) fn option(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    p: Palette,
) -> Button {
    button_base(id, p).child(
        row()
            .gap(px(7.))
            .child(ellipsis(text).max_w(px(210.)))
            .child(icon("chevron-down", 13.).text_color(rgb(p.sub))),
    )
}
pub(super) fn switch(
    id: impl Into<ElementId>,
    label: &'static str,
    checked: bool,
    p: Palette,
) -> Switch {
    Switch::new(id)
        .checked(checked)
        .color(rgb(p.blue))
        .accessibility_label(label)
}
pub(super) fn popup(p: Palette) -> Div {
    column()
        .bg(rgba((p.panel << 8) | 0xf9))
        .border_1()
        .border_color(rgb(p.border))
        .rounded(px(15.))
        .shadow_lg()
        .occlude()
}
fn titlebar(p: Palette, maximized: bool) -> Div {
    use std::sync::{Arc, LazyLock};
    static LOGO: LazyLock<Arc<gpui::Image>> = LazyLock::new(|| {
        Arc::new(gpui::Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../../assets/pomdesk-40.png").to_vec(),
        ))
    });
    row()
        .flex_shrink_0()
        .h(px(38.))
        .child(
            row()
                .flex_1()
                .h_full()
                .pl(px(14.))
                .gap(px(10.))
                .window_control_area(WindowControlArea::Drag)
                .child(img(Arc::clone(&LOGO)).size(px(19.)).flex_shrink_0())
                .child(
                    div()
                        .font_family("Segoe UI")
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(14.5))
                        .child("PomDesk"),
                )
                .child(sub("设置中心", p)),
        )
        .children(
            [
                ("window-minimize", WindowControlArea::Min),
                (
                    if maximized {
                        "window-restore"
                    } else {
                        "window-maximize"
                    },
                    WindowControlArea::Max,
                ),
                ("window-close", WindowControlArea::Close),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (name, area))| {
                row()
                    .id(("window", i))
                    .w(px(46.))
                    .h_full()
                    .justify_center()
                    .window_control_area(area)
                    .hover(move |d| {
                        if i == 2 {
                            d.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff))
                        } else {
                            d.bg(rgb(p.selected))
                        }
                    })
                    .child(icon(name, 14.).text_color(rgb(p.text)))
            }),
        )
}

pub(super) const PAGES: [(Page, &str, &str); 8] = [
    (Page::General, "常规", "settings"),
    (Page::Style, "外观", "palette"),
    (Page::Interaction, "交互", "mouse-pointer-2"),
    (Page::Manage, "盒子管理", "layout-grid"),
    (Page::Organize, "整理规则", "sliders-horizontal"),
    (Page::Backups, "备份与恢复", "clock"),
    (Page::Extensions, "扩展", "square-plus"),
    (Page::About, "关于", "info"),
];

impl Editor {
    fn navigation(&self, p: Palette, cx: &Context<Self>) -> Div {
        let mut list = column()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .id("nav")
            .pb(px(12.));
        let active_page = if self.box_detail() {
            Page::Manage
        } else {
            self.page
        };
        for (n, (page, title, glyph)) in PAGES.into_iter().enumerate() {
            let group = match page {
                Page::General => "偏好设置",
                Page::Manage => "桌面",
                Page::Backups => "更多",
                _ => "",
            };
            if !group.is_empty() {
                list = list.child(
                    sub(group, p)
                        .flex_shrink_0()
                        .mt(px(if n == 0 { 24. } else { 23. }))
                        .mb(px(5.))
                        .pl(px(10.)),
                );
            }
            let active = active_page == page;
            list = list.child(
                row()
                    .id(("nav", n))
                    .h(px(34.))
                    .flex_shrink_0()
                    .px(px(10.))
                    .gap(px(10.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(active, |r| r.bg(rgb(p.selected)))
                    .when(!active, |r| r.hover(move |r| r.bg(rgb(p.hover))))
                    .child(icon(glyph, 16.).text_color(rgb(p.text)))
                    .child(title)
                    .on_click(cx.listener(move |e, _, w, cx| {
                        if !e.saving {
                            e.scope = None;
                            e.show(page, w, cx);
                        }
                    })),
            );
        }
        column().flex_1().min_h_0().child(list)
    }

    fn sidebar(&self, p: Palette, cx: &Context<Self>) -> Div {
        let list = if self.search.query.is_empty() {
            self.navigation(p, cx)
        } else {
            self.results(p, cx)
        };
        column()
            .w(px(SIDEBAR))
            .flex_shrink_0()
            .h_full()
            .px(px(10.))
            .pt(px(15.))
            .child(
                row()
                    .mx(px(3.))
                    .h(px(32.))
                    .flex_shrink_0()
                    .border_1()
                    .rounded(px(17.))
                    .border_color(rgb(p.border))
                    .px(px(10.))
                    .gap(px(7.))
                    .child(icon("search", 16.).text_color(rgb(p.sub)))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(self.input(Field::Search))
                                .appearance(false)
                                .small()
                                .cleanable(true)
                                .aria_label("搜索设置"),
                        ),
                    ),
            )
            .child(list)
    }
    fn header(&self, p: Palette, cx: &Context<Self>) -> Div {
        let title = if self.collection.is_some() {
            "收纳预览"
        } else if self.selected.is_some() {
            "编辑规则"
        } else {
            PAGES[self.page as usize].1
        };
        let heading = row()
            .h(px(59.))
            .pt(px(26.))
            .mb(px(TITLE_GAP))
            .flex_shrink_0()
            .justify_between()
            .gap(px(14.));
        if self.box_detail() && self.collection.is_none() {
            let (_, name) = self.scope_label(self.scope);
            return heading
                .justify_start()
                .gap(px(8.))
                .child(
                    Button::new("back-to-boxes")
                        .ghost()
                        .size(px(32.))
                        .p_0()
                        .rounded_full()
                        .tooltip("返回盒子管理")
                        .accessibility_label("返回盒子管理")
                        .child(icon("arrow-left", 19.).text_color(rgb(p.text)))
                        .on_click(cx.listener(|e, _, w, cx| e.show(Page::Manage, w, cx))),
                )
                .child(
                    ellipsis(name)
                        .text_size(px(24.))
                        .line_height(px(33.))
                        .font_weight(FontWeight::MEDIUM),
                );
        }
        let mut head = heading.child(
            div()
                .flex_shrink_0()
                .text_size(px(24.))
                .line_height(px(33.))
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        );
        if self.collection.is_some() {
            return head.child(self.collection_actions(p, cx));
        }
        if self.selected.is_some() {
            return head.child(self.rule_actions(p, cx));
        }
        if self.page == Page::Backups {
            return head.child(self.action("backup", "立即备份", Management::Backup, cx));
        }
        if self.page == Page::Organize {
            return head.child(self.rule_toolbar(p, cx));
        }
        if self.page == Page::Style || self.page == Page::Interaction {
            let (glyph, label) = self.scope_label(self.scope);
            head = head.child(
                button_base("scope", p)
                    .child(
                        row()
                            .gap(px(7.))
                            .text_color(rgb(p.text))
                            .child(icon(glyph, 16.).text_color(rgb(p.text)))
                            .child(ellipsis(label).max_w(px(220.)))
                            .child(icon("chevron-down", 13.).text_color(rgb(p.sub))),
                    )
                    .on_click(cx.listener(|e, ev: &ClickEvent, _, cx| {
                        e.menu = Some((Menu::Scope, ev.position()));
                        cx.notify();
                    })),
            );
        }
        head
    }
    fn alert(&self, p: Palette, cx: &Context<Self>) -> Div {
        let color = if self.failure { p.red } else { p.text };
        row()
            .absolute()
            .bottom(px(18.))
            .left(px(26.))
            .right(px(26.))
            .justify_center()
            .child(
                row()
                    .max_w(px(580.))
                    .min_w_0()
                    .occlude()
                    .gap(px(10.))
                    .rounded(px(14.))
                    .shadow_lg()
                    .px(px(14.))
                    .py(px(9.))
                    .bg(rgb(p.panel))
                    .border_1()
                    .border_color(rgb(p.border))
                    .child(
                        icon(if self.failure { "circle-alert" } else { "info" }, 16.)
                            .text_color(rgb(color)),
                    )
                    .child(
                        column()
                            .min_w_0()
                            .max_h(px(120.))
                            .overflow_y_scrollbar()
                            .id("alert-text")
                            .child(
                                div()
                                    .pr(px(15.))
                                    .text_color(rgb(color))
                                    .child(self.message.clone()),
                            ),
                    )
                    .when(self.show_undo && !self.failure, |r| {
                        r.child(
                            pill("undo-preference", "撤销", p)
                                .on_click(cx.listener(|e, _, w, cx| e.undo_settings(w, cx))),
                        )
                    })
                    .child(
                        Button::new("dismiss-alert")
                            .ghost()
                            .small()
                            .child(icon("x", 14.).text_color(rgb(p.sub)))
                            .on_click(cx.listener(|e, _, _, cx| {
                                e.message.clear();
                                e.show_undo = false;
                                cx.notify();
                            })),
                    ),
            )
    }
    pub(super) fn scroll_id(&self) -> usize {
        if self.collection.is_some() {
            12
        } else if self.selected.is_some() {
            13
        } else if self.box_detail() {
            14 + usize::from(self.page == Page::Interaction)
        } else if self.page == Page::Style {
            8 + self.style_page as usize
        } else {
            self.page as usize
        }
    }
    fn page_panel(&self, p: Palette, pad: f32, cx: &mut Context<Self>) -> Div {
        let body = if let Some(collection) = &self.collection {
            collection.view(p, cx)
        } else {
            match self.page {
                Page::General => self.general(p, cx),
                Page::Style => self.appearance(p, cx),
                Page::Interaction => self.interaction(p, cx),
                Page::Manage => self.manage(p, cx),
                Page::Organize => self.organize(p, cx),
                Page::Backups => self.backups(p, cx),
                Page::Extensions => self.extensions(p, cx),
                Page::About => self.about(p, cx),
            }
        };
        let scroll_id = self.scroll_id();
        let scroll = &self.scrolls[scroll_id];
        let heading = column()
            .flex_shrink_0()
            .px(px(pad))
            .child(self.header(p, cx))
            .when(
                (self.page == Page::Style || self.box_detail()) && self.collection.is_none(),
                |d| d.child(self.tabs(p, cx)),
            );
        column()
            .relative()
            .h_full()
            .flex_1()
            .min_w_0()
            .bg(rgb(p.panel))
            .border_t_1()
            .border_l_1()
            .border_color(rgb(p.line))
            .rounded_tl(px(12.))
            .child(heading)
            .child(
                column()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        column()
                            .id(("body", scroll_id))
                            .size_full()
                            .track_scroll(scroll)
                            .overflow_y_scroll()
                            .child(column().flex_shrink_0().px(px(pad)).pb(px(28.)).child(body)),
                    )
                    .child(panel_scrollbar(scroll, p, scroll_id)),
            )
            .when(!self.message.is_empty() && self.dialog.is_none(), |d| {
                d.child(self.alert(p, cx))
            })
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        if !cx.has_active_drag() {
            self.sorting = None;
        }
        self.search.sync(self.text(Field::Search, cx));
        let pad = page_padding(window.viewport_size().width.into());
        column()
            .relative()
            .size_full()
            .bg(rgba(p.chrome))
            .text_size(px(14.25))
            .line_height(px(21.))
            .text_color(rgb(p.text))
            .font_family("Microsoft YaHei UI")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::search_key))
            .on_key_down(cx.listener(Self::key))
            .child(titlebar(p, window.is_maximized()))
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(p, cx))
                    .child(self.page_panel(p, pad, cx)),
            )
            .when(self.dialog.is_some() && self.collection.is_none(), |d| {
                d.child(self.dialog_view(p, cx))
            })
            .when(
                self.dialog.is_some() && self.failure && !self.message.is_empty(),
                |d| d.child(self.alert(p, cx)),
            )
            .when_some(self.menu, |d, (menu, pos)| {
                d.child(self.menu_view(menu, pos, pad, window, cx))
            })
            .when(self.box_popup.is_some(), |d| {
                d.child(box_popup::overlay(self, window, cx))
            })
    }
}
