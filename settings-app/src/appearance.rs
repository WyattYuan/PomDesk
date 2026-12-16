use super::*;
use gpui_kit::component::scroll::ScrollableElement;
use layout::*;
use preferences::{Edge, Style};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StylePage {
    Box,
    Icons,
    Title,
}

#[derive(Clone, Copy)]
pub(super) enum Menu {
    Scope,
    Copy,
    Background,
    Font(FontSlot),
    Color(FontSlot),
    TitlePosition,
    TitleAlign,
    TabPosition,
    TabAlign,
    Theme,
    Renderer,
    Target,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FontSlot {
    Title,
    Tab,
    Label,
    Background,
}

impl FontSlot {
    fn global(self, s: &mut Fonts) -> &mut String {
        match self {
            Self::Title => &mut s.title,
            Self::Tab => &mut s.tab,
            Self::Label => &mut s.label,
            Self::Background => &mut s.background,
        }
    }
    fn custom(self, s: &mut FontOverrides) -> &mut Option<String> {
        match self {
            Self::Title => &mut s.title,
            Self::Tab => &mut s.tab,
            Self::Label => &mut s.label,
            Self::Background => &mut s.background,
        }
    }
}

#[derive(Clone, Copy)]
struct Property<T> {
    global: fn(&mut Style) -> &mut T,
    custom: fn(&mut Overrides) -> &mut Option<T>,
}

macro_rules! prop {
    ($f:ident) => {
        Property {
            global: |s| &mut s.$f,
            custom: |s| &mut s.$f,
        }
    };
}

impl FontSlot {
    fn color(self) -> Property<u32> {
        match self {
            Self::Title => prop!(title_color),
            Self::Tab => prop!(tab_color),
            Self::Label => prop!(label_color),
            Self::Background => prop!(background_color),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Adjust {
    Size,
    Background,
    Radius,
    Whole,
    Border,
    Title,
    Tab,
    Label,
}

impl Adjust {
    pub const ALL: [Self; 8] = [
        Self::Size,
        Self::Background,
        Self::Radius,
        Self::Whole,
        Self::Border,
        Self::Title,
        Self::Tab,
        Self::Label,
    ];
    pub fn range(self) -> (f32, f32) {
        match self {
            Self::Size => (32., 80.),
            Self::Background | Self::Whole | Self::Border => (0., 100.),
            Self::Radius => (0., 24.),
            _ => (10., 32.),
        }
    }
    fn prop(self) -> Property<i32> {
        match self {
            Self::Size => prop!(icon_size),
            Self::Background => prop!(opacity),
            Self::Radius => prop!(radius),
            Self::Whole => prop!(whole_opacity),
            Self::Border => prop!(border_opacity),
            Self::Title => prop!(title_size),
            Self::Tab => prop!(tab_size),
            Self::Label => prop!(label_size),
        }
    }
    fn opacity(self) -> bool {
        matches!(self, Self::Background | Self::Whole | Self::Border)
    }
    fn convert(self, n: i32) -> i32 {
        if self.opacity() { 100 - n } else { n }
    }
    fn read(self, mut s: Style) -> i32 {
        self.convert(*(self.prop().global)(&mut s))
    }
}

impl Editor {
    fn style(&self) -> Style {
        self.scope
            .map_or(self.draft.defaults, |id| self.draft.style(id))
    }
    fn font(&self, slot: FontSlot) -> String {
        let mut fonts = self
            .scope
            .map_or_else(|| self.draft.fonts.clone(), |id| self.draft.fonts(id));
        std::mem::take(slot.global(&mut fonts))
    }
    pub(super) fn set_font(&mut self, slot: FontSlot, value: String, cx: &mut Context<Self>) {
        if let Some(id) = self.scope {
            *slot.custom(self.draft.custom_fonts.entry(id).or_default()) = Some(value);
        } else {
            *slot.global(&mut self.draft.fonts) = value;
        }
        self.changed(cx);
    }
    fn write<T>(&mut self, prop: Property<T>, value: T) {
        if let Some(id) = self.scope {
            *(prop.custom)(self.draft.boxes.entry(id).or_default()) = Some(value);
        } else {
            *(prop.global)(&mut self.draft.defaults) = value;
        }
    }
    pub(super) fn sync_sliders(&self, w: &mut Window, cx: &mut App) {
        let style = self.style();
        for key in Adjust::ALL {
            self.sliders[key as usize].update(cx, |slider, cx| {
                slider.set_value(key.read(style) as f32, w, cx)
            });
        }
    }
    pub(super) fn adjust(&mut self, key: Adjust, value: i32, cx: &mut Context<Self>) {
        if value != key.read(self.style()) {
            self.write(key.prop(), key.convert(value));
            self.preview_slider(cx);
        }
    }
    fn restore(&mut self, id: u64) {
        if let Some(s) = self.draft.boxes.get_mut(&id) {
            *s = Overrides {
                locked: s.locked,
                auto_fold: s.auto_fold,
                internal: s.internal,
                sort: s.sort,
                hover_tabs: s.hover_tabs,
                categories: s.categories,
                hide_empty: s.hide_empty,
                ..Default::default()
            };
            if *s == Overrides::default() {
                self.draft.boxes.remove(&id);
            }
        }
        self.draft.custom_fonts.remove(&id);
    }
    pub(super) fn reset(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.scope {
            self.restore(id);
        } else {
            let s = self.draft.defaults;
            self.draft.defaults = Style {
                locked: s.locked,
                auto_fold: s.auto_fold,
                internal: s.internal,
                sort: s.sort,
                hover_tabs: s.hover_tabs,
                categories: s.categories,
                hide_empty: s.hide_empty,
                ..Default::default()
            };
            self.draft.fonts = Fonts::default();
        }
        self.sync_sliders(w, cx);
        self.changed_with_undo("外观已恢复默认设置。", cx);
    }
    fn copy_theme(&mut self, to: u64, cx: &mut Context<Self>) {
        let s = self.draft.boxes.entry(to).or_default().to_owned();
        let theme = Overrides {
            locked: s.locked,
            auto_fold: s.auto_fold,
            internal: s.internal,
            sort: s.sort,
            hover_tabs: s.hover_tabs,
            categories: s.categories,
            hide_empty: s.hide_empty,
            ..self.style().into()
        };
        self.draft.boxes.insert(to, theme);
        self.draft.custom_fonts.insert(
            to,
            FontOverrides {
                label: Some(self.font(FontSlot::Label)),
                title: Some(self.font(FontSlot::Title)),
                tab: Some(self.font(FontSlot::Tab)),
                background: Some(self.font(FontSlot::Background)),
            },
        );
        self.changed(cx);
    }

    fn inherited<T: Copy + 'static>(
        &self,
        base: Div,
        label: &'static str,
        prop: Property<T>,
        cx: &Context<Self>,
    ) -> Div {
        let Some(id) = self.scope else {
            return base;
        };
        let mut custom = self.draft.boxes.get(&id).copied().unwrap_or_default();
        let linked = (prop.custom)(&mut custom).is_none();
        base.child(
            self.link_button(label, linked)
                .on_click(cx.listener(move |e, _, w, cx| {
                    let value = linked.then(|| *(prop.global)(&mut e.draft.defaults));
                    *(prop.custom)(e.draft.boxes.entry(id).or_default()) = value;
                    e.sync_sliders(w, cx);
                    e.changed(cx);
                })),
        )
    }
    fn link_button(&self, label: &'static str, linked: bool) -> Button {
        Button::new(SharedString::from(format!("inherit-{label}")))
            .ghost()
            .small()
            .px(px(5.))
            .text_color(rgb(self.palette().sub))
            .label(if linked {
                "跟随全局"
            } else {
                "恢复全局"
            })
    }
    fn toggle(&self, label: &'static str, prop: Property<bool>, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let checked = *(prop.global)(&mut self.style());
        self.inherited(self.setting(label, "", p), label, prop, cx)
            .child(switch(label, label, checked, p).on_change(cx.listener(
                move |e, v: &bool, _, cx| {
                    e.write(prop, *v);
                    e.changed(cx);
                },
            )))
    }
    fn slider(
        &self,
        label: &'static str,
        hint: &'static str,
        key: Adjust,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette();
        let n = key.read(self.style());
        let text = if key.opacity() {
            format!("{n}%")
        } else {
            format!("{n} DIP")
        };
        self.inherited(self.setting(label, hint, p), label, key.prop(), cx)
            .child(
                row()
                    .w(px(214.))
                    .child(
                        div().flex_1().min_w_0().child(
                            Slider::new(&self.sliders[key as usize])
                                .accessibility_label(label)
                                .bg(rgb(p.blue))
                                .text_color(rgb(0xffffff)),
                        ),
                    )
                    .child(
                        div()
                            .w(px(56.))
                            .text_right()
                            .text_size(px(12.5))
                            .child(text),
                    ),
            )
    }
    fn font_setting(&self, label: &'static str, slot: FontSlot, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let mut line = self.setting(label, "", p);
        if let Some(id) = self.scope {
            let mut f = self
                .draft
                .custom_fonts
                .get(&id)
                .cloned()
                .unwrap_or_default();
            let linked = slot.custom(&mut f).is_none();
            line = line.child(self.link_button(label, linked).on_click(cx.listener(
                move |e, _, _, cx| {
                    let value = linked.then(|| slot.global(&mut e.draft.fonts).clone());
                    *slot.custom(e.draft.custom_fonts.entry(id).or_default()) = value;
                    e.changed(cx);
                },
            )));
        }
        let val = self.font(slot);
        let (label_text, menu) = if slot == FontSlot::Background {
            let path = Path::new(&val)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("无")
                .to_owned();
            (path, Menu::Background)
        } else {
            (val, Menu::Font(slot))
        };
        line.child(self.menu_button(label, label_text, menu, cx))
    }

    pub(super) fn menu_button(
        &self,
        id: &'static str,
        text: impl Into<SharedString>,
        menu: Menu,
        cx: &Context<Self>,
    ) -> Button {
        option(id, text, self.palette()).on_click(cx.listener(move |e, ev: &ClickEvent, _, cx| {
            e.menu = Some((menu, ev.position()));
            cx.notify();
        }))
    }
    fn color_setting(&self, label: &'static str, slot: FontSlot, cx: &Context<Self>) -> Div {
        let p = self.palette();
        let prop = slot.color();
        let color = *(prop.global)(&mut self.style());
        self.inherited(self.setting(label, "", p), label, prop, cx)
            .child(
                div()
                    .size(px(17.))
                    .rounded(px(5.))
                    .bg(rgb(color))
                    .border_1()
                    .border_color(rgb(p.border)),
            )
            .child(
                pill(label, format!("#{color:06X}"), p).on_click(cx.listener(
                    move |e, ev: &ClickEvent, w, cx| {
                        e.set_text(Field::Color, format!("#{color:06X}"), w, cx);
                        e.menu = Some((Menu::Color(slot), ev.position()));
                        cx.notify();
                    },
                )),
            )
    }
    pub(super) fn tabs(&self, p: Palette, cx: &Context<Self>) -> Div {
        let actions = row()
            .gap(px(8.))
            .mt(px(-5.))
            .when(self.scope.is_some() && self.boxes.len() > 1, |r| {
                r.child(
                    Button::new("copy")
                        .ghost()
                        .small()
                        .label("复制主题到…")
                        .on_click(cx.listener(|e, ev: &ClickEvent, _, cx| {
                            e.menu = Some((Menu::Copy, ev.position()));
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("reset")
                    .ghost()
                    .small()
                    .text_color(rgb(p.sub))
                    .child(
                        row()
                            .gap(px(6.))
                            .child(icon("rotate-ccw", 14.).text_color(rgb(p.sub)))
                            .child(if self.scope.is_some() {
                                "跟随全局"
                            } else {
                                "恢复默认"
                            }),
                    )
                    .on_click(cx.listener(|e, _, w, cx| e.reset(w, cx))),
            );
        if self.box_detail() {
            return group_line(p)
                .gap(px(24.))
                .children(
                    [(Page::Style, "外观"), (Page::Interaction, "交互")]
                        .into_iter()
                        .map(|(page, label)| {
                            tab_label(label, self.page == page, p)
                                .on_click(cx.listener(move |e, _, win, cx| e.show(page, win, cx)))
                        }),
                )
                .child(div().flex_1())
                .when(self.page == Page::Style, |r| r.child(actions));
        }
        group_line(p)
            .gap(px(24.))
            .children(
                [
                    (StylePage::Box, "盒子"),
                    (StylePage::Icons, "图标与文字"),
                    (StylePage::Title, "标题与标签"),
                ]
                .into_iter()
                .map(|(tab, label)| {
                    tab_label(label, self.style_page == tab, p).on_click(cx.listener(
                        move |e, _, _, cx| {
                            e.search.clear_highlight();
                            e.style_page = tab;
                            cx.notify();
                        },
                    ))
                }),
            )
            .child(div().flex_1())
            .child(actions)
    }
    pub(super) fn appearance(&self, p: Palette, cx: &Context<Self>) -> Div {
        if self.box_detail() {
            return column().children(
                [StylePage::Box, StylePage::Icons, StylePage::Title]
                    .into_iter()
                    .map(|tab| self.appearance_section(tab, p, cx)),
            );
        }
        self.appearance_section(self.style_page, p, cx)
    }
    fn appearance_section(&self, tab: StylePage, p: Palette, cx: &Context<Self>) -> Div {
        let s = self.style();
        match tab {
            StylePage::Box => column()
                .child(section("背景", p))
                .child(self.toggle("背景模糊", prop!(blur), cx))
                .child(self.slider("背景透明度", "", Adjust::Background, cx))
                .child(self.slider("圆角半径", "", Adjust::Radius, cx))
                .child(self.toggle("显示边框", prop!(border), cx))
                .child(self.font_setting("背景图片", FontSlot::Background, cx))
                .child(section("整个盒子", p))
                .child(self.slider(
                    "盒子透明度",
                    "同时调节背景、图标和文字。",
                    Adjust::Whole,
                    cx,
                ))
                .child(self.toggle("鼠标悬停时完全可见", prop!(hover_visible), cx))
                .child(section("颜色", p))
                .child(self.color_setting("背景底色", FontSlot::Background, cx))
                .when(s.border, |c| {
                    c.child(self.slider("边框透明度", "", Adjust::Border, cx))
                }),
            StylePage::Icons => column()
                .child(section("图标", p))
                .child(self.slider("图标大小", "", Adjust::Size, cx))
                .child(self.toggle("显示文件名", prop!(labels), cx))
                .child(section("文件名", p))
                .child(self.font_setting("文件名字体", FontSlot::Label, cx))
                .child(self.slider("文件名字号", "", Adjust::Label, cx))
                .child(self.color_setting("文件名颜色", FontSlot::Label, cx))
                .child(self.toggle("文件名阴影", prop!(label_shadow), cx)),
            StylePage::Title => column()
                .child(section("标题", p))
                .child(self.toggle("显示标题", prop!(show_title), cx))
                .child(
                    self.inherited(
                        self.setting("标题位置", "", p),
                        "标题位置",
                        prop!(title_bottom),
                        cx,
                    )
                    .child(self.menu_button(
                        "title-side",
                        if s.title_bottom { "底部" } else { "顶部" },
                        Menu::TitlePosition,
                        cx,
                    )),
                )
                .child(
                    self.inherited(
                        self.setting("标题对齐", "", p),
                        "标题对齐",
                        prop!(title_align),
                        cx,
                    )
                    .child(self.menu_button(
                        "title-align",
                        alignment(s.title_align),
                        Menu::TitleAlign,
                        cx,
                    )),
                )
                .child(self.toggle("映射标题显示文件夹图标", prop!(folder_icon), cx))
                .child(self.font_setting("标题字体", FontSlot::Title, cx))
                .child(self.slider("标题字号", "", Adjust::Title, cx))
                .child(self.color_setting("标题颜色", FontSlot::Title, cx))
                .child(self.toggle("标题阴影", prop!(title_shadow), cx))
                .child(section("标签", p))
                .child(
                    self.inherited(
                        self.setting("标签位置", "", p),
                        "标签位置",
                        prop!(tab_position),
                        cx,
                    )
                    .child(self.menu_button(
                        "tab-side",
                        position(s.tab_position),
                        Menu::TabPosition,
                        cx,
                    )),
                )
                .child(
                    self.inherited(
                        self.setting("标签对齐", "", p),
                        "标签对齐",
                        prop!(tab_align),
                        cx,
                    )
                    .child(self.menu_button(
                        "tab-align",
                        alignment(s.tab_align),
                        Menu::TabAlign,
                        cx,
                    )),
                )
                .child(self.font_setting("标签字体", FontSlot::Tab, cx))
                .child(self.slider("标签字号", "", Adjust::Tab, cx))
                .child(self.color_setting("标签颜色", FontSlot::Tab, cx))
                .child(self.toggle("标签阴影", prop!(tab_shadow), cx)),
        }
    }
    pub(super) fn interaction(&self, p: Palette, cx: &Context<Self>) -> Div {
        let mut body = column()
            .child(if self.box_detail() {
                section("盒子", p)
            } else {
                first_section("盒子", p)
            })
            .child(self.toggle("锁定位置和大小", prop!(locked), cx))
            .child(self.toggle("悬停展开已收起的盒子", prop!(auto_fold), cx));
        if let Some(id) = self.scope {
            let kind = self.info(id).kind;
            if matches!(kind, BoxKind::Mapped | BoxKind::Storage) {
                body = body.child(section("文件夹", p)).child(self.toggle(
                    "在盒子内浏览子文件夹",
                    prop!(internal),
                    cx,
                ));
            }
            if kind == BoxKind::Mapped {
                body = body
                    .child(self.toggle("按规则显示分类标签", prop!(categories), cx))
                    .child(self.toggle("隐藏空分类", prop!(hide_empty), cx));
            }
            return body;
        }
        body.child(section("全局操作", p))
            .child(self.flag(
                "拖动和调整大小时吸附",
                "",
                self.draft.snap,
                |s| &mut s.snap,
                cx,
            ))
            .child(self.flag(
                "双击桌面空白处隐藏或显示图标和盒子",
                "",
                self.draft.double_click_hide,
                |s| &mut s.double_click_hide,
                cx,
            ))
            .child(self.flag(
                "播放动画",
                "遵循系统的减少动态效果设置。",
                self.draft.animations,
                |s| &mut s.animations,
                cx,
            ))
            .child(self.hotkey_row(p, cx))
    }
    pub(super) fn scope_label(&self, id: Option<u64>) -> (&'static str, String) {
        let Some(id) = id else {
            return ("layout-grid", "所有盒子".to_owned());
        };
        let label = self
            .boxes
            .iter()
            .find(|b| b.0 == id)
            .map(|b| b.1.clone())
            .unwrap_or_default();
        (self.info(id).description(None).0, label)
    }

    fn choose(
        &mut self,
        menu: Menu,
        i: usize,
        value: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        match menu {
            Menu::Scope => {
                self.scope = i.checked_sub(1).map(|i| self.boxes[i].0);
                self.sync_sliders(w, cx);
            }
            Menu::Copy => self.copy_theme(self.boxes[i].0, cx),
            Menu::Font(slot) => self.set_font(slot, value.to_owned(), cx),
            Menu::Background if i == 0 => self.set_font(FontSlot::Background, String::new(), cx),
            Menu::Background => self.pick(desktop::Pick::Background, w, cx),
            Menu::TitlePosition => self.write(prop!(title_bottom), i == 1),
            Menu::TitleAlign => self.write(
                prop!(title_align),
                [Align::Left, Align::Center, Align::Right][i],
            ),
            Menu::TabAlign => self.write(
                prop!(tab_align),
                [Align::Left, Align::Center, Align::Fill][i],
            ),
            Menu::TabPosition => self.write(
                prop!(tab_position),
                [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right][i],
            ),
            Menu::Target => self.set_text(Field::Target, value.to_owned(), w, cx),
            Menu::Theme => {
                self.draft.theme = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark][i];
                self.dark = apply_theme(self.draft.theme, w.appearance(), cx);
            }
            Menu::Renderer => {
                self.draft.renderer = [Renderer::Auto, Renderer::Hardware, Renderer::Software][i]
            }
            Menu::Color(slot) => {
                let hex = value.trim_start_matches('#');
                if hex.len() != 6 || !hex.as_bytes().iter().all(u8::is_ascii_hexdigit) {
                    self.report("颜色应为六位十六进制数，例如 #FFFFFF。", true, cx);
                    return;
                }
                self.write(slot.color(), u32::from_str_radix(hex, 16).unwrap());
            }
        }
        if matches!(
            menu,
            Menu::Scope | Menu::Target | Menu::Copy | Menu::Font(_) | Menu::Background
        ) {
            cx.notify();
        } else {
            self.changed(cx);
        }
    }

    pub(super) fn menu_view(
        &self,
        menu: Menu,
        pos: Point<Pixels>,
        pad: f32,
        win: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette();
        let style = self.style();
        let (labels, selected): (Vec<String>, Option<usize>) = match menu {
            Menu::Scope => (
                std::iter::once("所有盒子".to_owned())
                    .chain(self.boxes.iter().map(|b| b.1.clone()))
                    .collect(),
                Some(
                    self.boxes
                        .iter()
                        .position(|b| Some(b.0) == self.scope)
                        .map_or(0, |i| i + 1),
                ),
            ),
            Menu::Copy => (self.boxes.iter().map(|b| b.1.clone()).collect(), None),
            Menu::Background => (
                strings(["无", "选择图片…"]),
                self.font(FontSlot::Background).is_empty().then_some(0),
            ),
            Menu::Font(slot) => {
                let current = self.font(slot);
                let names = cx.text_system().all_font_names();
                let idx = names.iter().position(|s| s == &current);
                (names, idx)
            }
            Menu::TitlePosition => (
                strings(["顶部", "底部"]),
                Some(usize::from(style.title_bottom)),
            ),
            Menu::TitleAlign => (
                strings(["左对齐", "居中", "右对齐"]),
                Some(style.title_align as usize),
            ),
            Menu::TabAlign => (
                strings(["左对齐", "居中", "均分"]),
                Some((style.tab_align as usize).min(2)),
            ),
            Menu::TabPosition => (
                strings(["顶部", "底部", "左侧", "右侧"]),
                Some(style.tab_position as usize),
            ),
            Menu::Theme => (
                strings(["跟随系统", "浅色", "深色"]),
                Some(self.draft.theme as usize),
            ),
            Menu::Renderer => (
                strings(["自动", "硬件", "软件"]),
                Some(self.draft.renderer as usize),
            ),
            Menu::Target => (self.targets.clone(), None),
            Menu::Color(_) => (vec![], None),
        };
        let mut list = column()
            .max_h(px(292.))
            .min_h_0()
            .overflow_y_scrollbar()
            .id("options");
        if matches!(menu, Menu::Color(_)) {
            list = list
                .child(
                    row().flex_wrap().gap(px(10.)).p(px(7.)).children(
                        [
                            "000000", "FFFFFF", "333333", "707074", "A5B6CC", "254470", "32554B",
                            "874D42", "E0CD95", "E4A6A5", "B8D1FF", "BFA7E3",
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, hex)| {
                            div()
                                .id(("color", i))
                                .size(px(24.))
                                .rounded(px(14.))
                                .bg(rgb(u32::from_str_radix(hex, 16).unwrap()))
                                .border_1()
                                .border_color(rgb(p.border))
                                .cursor_pointer()
                                .on_click(
                                    cx.listener(move |e, _, w, cx| e.choose(menu, i, hex, w, cx)),
                                )
                        }),
                    ),
                )
                .child(
                    row()
                        .gap(px(5.))
                        .p(px(6.))
                        .child(
                            div().flex_1().child(
                                Input::new(self.input(Field::Color)).aria_label("十六进制颜色"),
                            ),
                        )
                        .child(pill("apply-color", "确定", p).on_click(cx.listener(
                            move |e, _, w, cx| e.choose(menu, 0, &e.text(Field::Color, cx), w, cx),
                        ))),
                );
        }
        for (i, label) in labels.iter().cloned().enumerate() {
            let glyph = match menu {
                Menu::Scope => Some(
                    self.scope_label(i.checked_sub(1).map(|n| self.boxes[n].0))
                        .0,
                ),
                Menu::Copy if Some(self.boxes[i].0) == self.scope => continue,
                Menu::Copy => Some(self.scope_label(Some(self.boxes[i].0)).0),
                _ => None,
            };
            list = list.child(
                row()
                    .id(("opt", i))
                    .h(px(36.))
                    .px(px(10.))
                    .flex_shrink_0()
                    .gap(px(9.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .hover(move |d| d.bg(rgb(p.hover)))
                    .when_some(glyph, |d, name| {
                        d.child(icon(name, 16.).text_color(rgb(p.text)))
                    })
                    .child(ellipsis(label.clone()).flex_1())
                    .when(selected == Some(i), |d| {
                        d.child(icon("check", 15.).text_color(rgb(p.text)))
                    })
                    .on_click(cx.listener(move |e, _, w, cx| e.choose(menu, i, &label, w, cx))),
            );
            if i == 0 && matches!(menu, Menu::Scope) {
                list = list.child(
                    div()
                        .h(px(1.))
                        .flex_shrink_0()
                        .mx(px(5.))
                        .my(px(4.))
                        .bg(rgb(p.line)),
                );
            }
        }
        let size = win.viewport_size();
        let height = if matches!(menu, Menu::Color(_)) {
            150.
        } else {
            (labels.len() as f32 * 36. + 26.).min(312.)
        };
        let top = if matches!(menu, Menu::Scope) {
            105.
        } else {
            (f32::from(pos.y) + 10.)
                .min(f32::from(size.height) - height - 8.)
                .max(8.)
        };
        let right = if matches!(menu, Menu::Copy) {
            (f32::from(size.width - pos.x) - 185.).max(10.)
        } else {
            pad
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .id("dismiss-options")
                    .on_click(cx.listener(|e, _, _, cx| {
                        e.menu = None;
                        cx.notify();
                    })),
            )
            .child(
                popup(p)
                    .absolute()
                    .right(px(right))
                    .top(px(top))
                    .w(px(236.))
                    .p(px(6.))
                    .child(list),
            )
    }
}
fn tab_label(label: &'static str, selected: bool, p: Palette) -> Stateful<Div> {
    row()
        .items_start()
        .id(label)
        .h_full()
        .border_b_2()
        .border_color(if selected { rgb(p.text) } else { rgba(0) })
        .cursor_pointer()
        .text_color(rgb(if selected { p.text } else { p.sub }))
        .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
        .hover(move |d| d.text_color(rgb(p.text)))
        .child(label)
}

fn strings<const N: usize>(items: [&str; N]) -> Vec<String> {
    items.into_iter().map(str::to_owned).collect()
}
fn position(value: Edge) -> &'static str {
    match value {
        Edge::Top => "顶部",
        Edge::Bottom => "底部",
        Edge::Left => "左侧",
        Edge::Right => "右侧",
    }
}
fn alignment(value: Align) -> &'static str {
    match value {
        Align::Left => "左对齐",
        Align::Center => "居中",
        Align::Right => "右对齐",
        Align::Fill => "均分",
    }
}
