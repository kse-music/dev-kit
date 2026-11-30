use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsCategory {
    General,
    Database,
    Api,
    Shortcuts,
    About,
}

impl SettingsCategory {
    const ENTRIES: [(Self, assets::IconName); 5] = [
        (Self::General, assets::IconName::SlidersHorizontal),
        (Self::Database, assets::IconName::Database),
        (Self::Api, assets::IconName::Send),
        (Self::Shortcuts, assets::IconName::Keyboard),
        (Self::About, assets::IconName::Info),
    ];

    fn label(self) -> &'static str {
        match self {
            Self::General => "通用",
            Self::Database => "数据库",
            Self::Api => "API",
            Self::Shortcuts => "快捷键",
            Self::About => "关于",
        }
    }
}

fn setting_row(label: &'static str, detail: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(div().font_weight(FontWeight::MEDIUM).child(label))
        .child(
            div()
                .text_size(px(12.))
                .text_color(p.muted)
                .child(detail.into()),
        )
}

impl Workbench {
    pub(super) fn open_api_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_category = SettingsCategory::Api;
        self.settings_feedback = None;
        self.select_module(Module::Settings, window, cx);
    }

    pub(super) fn set_database_sidebar_auto_hide(
        &mut self,
        auto_hide: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.database.sidebar_auto_hide == auto_hide {
            return;
        }
        self.database.sidebar_auto_hide = auto_hide;
        self.database.sidebar_open = false;
        if auto_hide {
            self.focus_current(window, cx);
        }
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let content = match self.settings_category {
            SettingsCategory::General => self.general_settings(p, cx),
            SettingsCategory::Database => self.database_settings(p, cx),
            SettingsCategory::Api => self.api_settings_view(cx),
            SettingsCategory::Shortcuts => Self::shortcut_settings(p),
            SettingsCategory::About => self.about_settings(p, cx),
        };
        div()
            .id("settings-workspace")
            .test_support()
            .size_full()
            .flex()
            .bg(p.panel)
            .child(
                div()
                    .id("settings-navigation")
                    .test_support()
                    .w(px(176.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .border_r_1()
                    .border_color(p.border)
                    .bg(p.background)
                    .child(
                        div()
                            .px_2()
                            .pb_2()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("设置"),
                    )
                    .children(
                        SettingsCategory::ENTRIES
                            .into_iter()
                            .map(|(category, icon)| {
                                Button::new(("settings-category", category as usize))
                                    .ghost()
                                    .h(px(34.))
                                    .w_full()
                                    .px_2()
                                    .accessibility_label(category.label())
                                    .child(
                                        div()
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .justify_start()
                                            .gap_2()
                                            .child(Icon::new(icon).size(px(16.)))
                                            .child(
                                                div()
                                                    .id("settings-category-label")
                                                    .test_support()
                                                    .child(category.label()),
                                            ),
                                    )
                                    .selected(self.settings_category == category)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings_category = category;
                                        this.settings_feedback = None;
                                        cx.notify();
                                    }))
                            }),
                    ),
            )
            .child(
                div()
                    .id(("settings-content", self.settings_category as usize))
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .py_5()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(660.))
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.settings_category.label()),
                            )
                            .child(content),
                    ),
            )
            .into_any_element()
    }

    fn general_settings(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let path = self.store.path().display().to_string();
        let themes = [
            (Some(ThemeMode::Light), "浅色", assets::IconName::Sun),
            (Some(ThemeMode::Dark), "深色", assets::IconName::Moon),
            (None, "跟随系统", assets::IconName::Monitor),
        ];
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(setting_row("界面主题", "应用于整个工作台和文档预览", p))
                    .child(
                        div().flex().flex_none().gap_2().children(
                            themes.into_iter().enumerate().map(
                                |(index, (preference, label, icon))| {
                                    let selected = self.theme_preference() == preference;
                                    Button::new(("settings-theme", index))
                                        .small()
                                        .label(label)
                                        .icon(Icon::new(icon))
                                        .selected(selected)
                                        .toggled(selected)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.set_theme_preference(preference, window, cx);
                                        }))
                                },
                            ),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .border_t_1()
                    .border_color(p.border)
                    .pt_4()
                    .child(setting_row("本地工作空间文件", path.clone(), p))
                    .child(
                        Button::new("settings-copy-workspace-path")
                            .small()
                            .flex_none()
                            .icon(Icon::new(assets::IconName::Copy))
                            .label("复制路径")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                            }),
                    ),
            )
            .into_any_element()
    }

    fn database_settings(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(setting_row(
                "连接侧栏",
                "鼠标移到活动栏与数据库工作区的交界处时展开侧栏，移出侧栏时自动收起",
                p,
            ))
            .child(
                div().flex().flex_none().gap_2().children(
                    [(false, "固定显示"), (true, "自动隐藏")].into_iter().map(
                        |(auto_hide, label)| {
                            Button::new(("settings-database-sidebar", usize::from(auto_hide)))
                                .small()
                                .label(label)
                                .selected(self.database.sidebar_auto_hide == auto_hide)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.set_database_sidebar_auto_hide(auto_hide, window, cx);
                                }))
                        },
                    ),
                ),
            )
            .into_any_element()
    }

    fn shortcut_settings(p: Palette) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .children(
                [
                    ("Ctrl K", "在首页或工具工作区搜索工具"),
                    ("Ctrl Enter", "运行当前工具、数据库命令或 API 请求"),
                    ("Ctrl Shift L", "切换到当前深浅色的另一种固定主题"),
                    ("Esc", "关闭弹层或取消当前编辑"),
                    ("Ctrl S", "在数据库查询编辑器中保存查询"),
                    ("F2", "重命名选中的表或连接分组"),
                    ("F5", "刷新选中的连接分组"),
                    ("Delete", "删除选中的表或连接分组"),
                    (
                        "Tab / Shift Tab",
                        "暂存当前单元格编辑并移动到下一格或上一格",
                    ),
                ]
                .into_iter()
                .map(|(key, label)| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .py_2()
                        .border_b_1()
                        .border_color(p.border)
                        .child(label)
                        .child(Self::badge(key, p))
                }),
            )
            .into_any_element()
    }
}
