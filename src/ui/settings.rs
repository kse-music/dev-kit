use super::*;
use devkit::preferences::{
    API_SIDEBAR_WIDTH, DATABASE_SIDEBAR_WIDTH, FONT_STOPS, Language, SIDEBAR_WIDTH,
};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};

const THEMES: [(Option<ThemeMode>, Option<ColorPalette>, &str); 7] = [
    (Some(ThemeMode::Light), None, "浅色"),
    (Some(ThemeMode::Dark), None, "深色"),
    (None, None, "跟随系统"),
    (Some(ThemeMode::Dark), Some(ColorPalette::Ion), "离子蓝"),
    (Some(ThemeMode::Light), Some(ColorPalette::Wisteria), "紫藤"),
    (Some(ThemeMode::Dark), Some(ColorPalette::InkGold), "墨金"),
    (Some(ThemeMode::Light), Some(ColorPalette::WarmSand), "暖砂"),
];
const LANGUAGES: [Language; 2] = [Language::Chinese, Language::English];

pub(super) struct AppearanceControls {
    theme: Entity<ChoiceState>,
    language: Entity<ChoiceState>,
    width: Entity<SliderState>,
    scale: Entity<SliderState>,
}

#[cfg(test)]
mod tests {
    use super::{
        ColorPalette, GeneralPreferences, Language, Module, Palette, SettingsCategory, Workspace,
    };
    use crate::ui::test_support::Harness;
    use gpui_kit::{
        AppContext, TestAppContext, component::Theme, point, px, size, test::TestWindowExt,
    };

    #[gpui_kit::test]
    fn general_preferences_apply_and_reopen_then_reset_only_general(cx: &mut TestAppContext) {
        let mut workspace = Workspace::default();
        workspace.models.local.claude = true;
        workspace.database.sidebar_auto_hide = true;
        workspace.database_sidebar_width = 310;
        workspace.api_sidebar_width = 275;
        workspace.api.settings.timeout_ms = 1_500;
        let mut h = Harness::with_workspace(cx, workspace);
        h.click(cx, ("module", Module::Settings as usize));
        h.select(cx, "settings-theme", 2);
        h.select(cx, "settings-language", 1);
        h.click(cx, ("settings-font-preset", 4usize));
        let width_slider = h.update(cx, |view, _, _| {
            ("slider", view.appearance_controls.width.entity_id())
        });
        cx.update_window(h.window.into(), |_, window, cx| {
            let width = window.find(width_slider).bounds().size.width;
            window.click_at(width_slider, point(width * 0.65, px(8.)), cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |view, window, cx| {
            assert_eq!(window.rem_size(), px(23.2));
            assert!(!view.workspace.dark);
            assert_eq!(
                cx.global::<Theme>().colors.primary,
                Palette::new(false).accent
            );
            assert_eq!(
                window
                    .find(("settings-category", SettingsCategory::Models as usize))
                    .label(),
                Some("Model Management")
            );
            let saved = view.store.load().unwrap();
            assert_eq!(
                saved.general,
                GeneralPreferences {
                    palette: Some(ColorPalette::Wisteria),
                    language: Language::English,
                    sidebar_width: 330,
                    font_scale: 145
                }
            );
        });
        h = h.reopen(cx);
        h.click(cx, ("module", Module::Tools as usize));
        h.update(cx, |_, window, _| {
            assert_eq!(window.rem_size(), px(23.2));
            // The scroll area excludes the sidebar's one-pixel border.
            assert_eq!(
                window.find("tools-explorer").bounds().size.width + px(1.),
                px(330.)
            );
        });
        h.click(cx, ("module", Module::Settings as usize));
        h.click(cx, "settings-general-reset");
        h.update(cx, |view, window, _| {
            let saved = view.store.load().unwrap();
            assert_eq!(saved.general, GeneralPreferences::default());
            assert!(saved.follow_system_theme);
            assert_eq!(window.find("settings-theme").value(), Some("跟随系统"));
            assert!(saved.database.sidebar_auto_hide);
            assert_eq!(saved.database_sidebar_width, 310);
            assert_eq!(saved.api_sidebar_width, 275);
            assert_eq!(saved.api.settings.timeout_ms, 1_500);
            assert!(saved.models.local.claude);
            assert_eq!(
                window
                    .find(("settings-category", SettingsCategory::Models as usize))
                    .label(),
                Some("模型管理")
            );
        });
    }

    #[gpui_kit::test]
    fn settings_sidebar_shares_tool_width_and_centers_the_two_column_page(cx: &mut TestAppContext) {
        use devkit::preferences::DEFAULT_SIDEBAR_WIDTH;

        let h = Harness::with_workspace(cx, Workspace::default());
        cx.simulate_window_resize(h.window.into(), size(px(1440.), px(940.)));
        let tool = ("module", Module::Tools as usize);
        let settings = ("module", Module::Settings as usize);
        h.click(cx, tool);
        let tools_width = h.update(cx, |_, window, _| {
            window.find("tools-explorer").bounds().size.width + px(1.)
        });
        assert_eq!(tools_width, px(f32::from(DEFAULT_SIDEBAR_WIDTH)));
        h.click(cx, settings);
        let (width_slider, scale_slider) = h.update(cx, |view, window, _| {
            assert_eq!(
                window.find("settings-navigation").bounds().size.width,
                tools_width
            );
            (
                ("slider", view.appearance_controls.width.entity_id()),
                ("slider", view.appearance_controls.scale.entity_id()),
            )
        });
        for target in [360., 224.] {
            cx.update_window(h.window.into(), |_, window, cx| {
                let nav = window.find("settings-navigation").bounds();
                window.drag(
                    point(nav.right(), nav.center().y),
                    point(nav.left() + px(target), nav.center().y),
                    cx,
                );
            })
            .unwrap();
            h.settle(cx);
            h.update(cx, |view, window, _| {
                assert_eq!(
                    window.find("settings-navigation").bounds().size.width,
                    px(target)
                );
                assert_eq!(
                    view.store.load().unwrap().general.sidebar_width,
                    target as u16
                );
                let page = window.find("settings-page-header").bounds();
                let pane = window
                    .find(("settings-content", SettingsCategory::Preferences as usize))
                    .bounds();
                assert!((page.center().x - pane.center().x).abs() <= px(1.));
                let theme = window.find("settings-theme").bounds();
                let language = window.find("settings-language").bounds();
                let width = window.find(width_slider).bounds();
                let scale = window.find(scale_slider).bounds();
                assert_eq!(theme.top(), language.top());
                assert_eq!(theme.left(), width.left());
                assert_eq!(language.left(), scale.left());
                assert_eq!(width.top(), scale.top());
                assert!(theme.right() < language.left());
                assert!(theme.bottom() < width.top());
                assert!(window.find(("settings-font-preset", 4usize)).visible());
            });
        }
        h.click(cx, tool);
        h.update(cx, |_, window, _| {
            assert_eq!(
                window.find("tools-explorer").bounds().size.width + px(1.),
                px(224.)
            );
        });
    }

    #[gpui_kit::test]
    fn settings_categories_share_page_layout_and_style(cx: &mut TestAppContext) {
        for (width, dark) in [(1920., false), (1000., true)] {
            let workspace = Workspace {
                dark,
                follow_system_theme: false,
                ..Workspace::default()
            };
            let h = Harness::with_workspace(cx, workspace);
            cx.simulate_window_resize(h.window.into(), size(px(width), px(900.)));
            h.click(cx, ("module", Module::Settings as usize));
            let (header, title_height) = h.update(cx, |_, window, _| {
                (
                    window.find("settings-page-header").bounds(),
                    window.find("settings-page-title").bounds().size.height,
                )
            });
            for (category, _) in SettingsCategory::ENTRIES {
                h.click(cx, ("settings-category", category as usize));
                h.update(cx, |_, window, _| {
                    let pane = ("settings-content", category as usize);
                    let title = window.within(pane).find("settings-page-title").bounds();
                    let page = window.find("settings-page-header").bounds();
                    assert_eq!(title.left(), header.left(), "{}", category.label());
                    assert_eq!(title.size.height, title_height, "{}", category.label());
                    assert_eq!(page.size.width, header.size.width, "{}", category.label());
                    let pane = window.find(pane).bounds();
                    assert!((page.center().x - pane.center().x).abs() <= px(1.));
                    let scale = window.scale_factor();
                    let palette = Palette::new(dark);
                    let quads = window.painted_quads();
                    assert!(
                        quads.iter().any(|quad| quad.bounds == pane.scale(scale)
                            && quad.background == palette.background.into()),
                        "{} page background",
                        category.label()
                    );
                    assert!(
                        quads.iter().any(|quad| quad.bounds == header.scale(scale)
                            && quad.border_widths.bottom == px(1.).scale(scale)
                            && quad.border_color == palette.border),
                        "{} header divider",
                        category.label()
                    );
                    let card_top = (header.bottom() + window.rem_size()).scale(scale);
                    assert!(
                        quads.iter().any(|quad| quad.bounds.top() == card_top
                            && quad.bounds.left() == page.left().scale(scale)
                            && quad.bounds.right() == page.right().scale(scale)
                            && quad.corner_radii.top_left > 0.0.into()
                            && quad.background == palette.panel.into()),
                        "{} first card",
                        category.label()
                    );
                });
            }
        }
    }
}

fn font_position(percent: u16) -> f32 {
    let index = FONT_STOPS
        .partition_point(|stop| *stop <= percent)
        .saturating_sub(1)
        .min(3);
    index as f32
        + f32::from(percent - FONT_STOPS[index])
            / f32::from(FONT_STOPS[index + 1] - FONT_STOPS[index])
}

fn font_percent(position: f32) -> u16 {
    let index = (position.floor() as usize).min(3);
    (f32::from(FONT_STOPS[index])
        + (position - index as f32) * f32::from(FONT_STOPS[index + 1] - FONT_STOPS[index]))
    .round() as u16
}

impl AppearanceControls {
    pub(super) fn new(
        workspace: &Workspace,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> (Self, [Subscription; 4]) {
        let settings = workspace.general;
        let theme = cx.new(|cx| {
            SelectState::new(
                Self::theme_labels(),
                Some(Self::theme_index(workspace)),
                window,
                cx,
            )
        });
        let language = cx.new(|cx| {
            SelectState::new(
                vec!["简体中文".into(), "English".into()],
                Some(Self::language_index(settings.language)),
                window,
                cx,
            )
        });
        let width = cx.new(|_| {
            SliderState::new()
                .min(f32::from(*SIDEBAR_WIDTH.start()))
                .max(f32::from(*SIDEBAR_WIDTH.end()))
                .default_value(f32::from(settings.sidebar_width))
        });
        let scale = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(4.)
                .step(0.05)
                .default_value(font_position(settings.font_scale))
        });
        let subscriptions = [
            cx.subscribe_in(
                &theme,
                window,
                |this, select, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    if let Some(index) = select.read(cx).selected_index(cx) {
                        let (preference, palette, _) = THEMES[index.row];
                        this.set_appearance_theme(preference, palette, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &language,
                window,
                |this, select, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    if let Some(index) = select.read(cx).selected_index(cx) {
                        this.set_interface_language(LANGUAGES[index.row], window, cx);
                    }
                },
            ),
            cx.subscribe_in(&width, window, |this, _, event, window, cx| {
                let (value, released) = slider_value(event);
                if let SliderValue::Single(value) = value {
                    this.resize_tool_sidebar(value.round() as u16, cx);
                    this.save_appearance_slider(released, window, cx);
                }
            }),
            cx.subscribe_in(&scale, window, |this, _, event, window, cx| {
                let (value, released) = slider_value(event);
                if let SliderValue::Single(value) = value {
                    this.scale_interface(font_percent(value), window, cx);
                    this.save_appearance_slider(released, window, cx);
                }
            }),
        ];
        (
            Self {
                theme,
                language,
                width,
                scale,
            },
            subscriptions,
        )
    }

    fn theme_labels() -> Vec<SharedString> {
        THEMES
            .iter()
            .map(|&(_, _, label)| tr(label).into())
            .collect()
    }

    fn theme_index(workspace: &Workspace) -> IndexPath {
        let mode = if workspace.dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        let preference = (!workspace.follow_system_theme).then_some(mode);
        let palette = workspace
            .general
            .palette
            .filter(|theme| preference.is_some() && theme.dark() == workspace.dark);
        IndexPath::new(
            THEMES
                .iter()
                .position(|&(entry, color, _)| entry == preference && color == palette)
                .expect("appearance theme is available"),
        )
    }

    fn language_index(language: Language) -> IndexPath {
        IndexPath::new(usize::from(language == Language::English))
    }

    pub(super) fn sync_theme(&self, workspace: &Workspace, window: &mut Window, cx: &mut App) {
        self.theme.update(cx, |state, cx| {
            state.set_selected_index(Some(Self::theme_index(workspace)), window, cx)
        });
    }
}

fn slider_value(event: &SliderEvent) -> (SliderValue, bool) {
    match *event {
        SliderEvent::Change(value) => (value, false),
        SliderEvent::Release(value) => (value, true),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsCategory {
    Preferences,
    Shortcuts,
    About,
    Models,
}

impl SettingsCategory {
    const ENTRIES: [(Self, assets::IconName); 4] = [
        (Self::Preferences, assets::IconName::SlidersHorizontal),
        (Self::Models, assets::IconName::Settings),
        (Self::Shortcuts, assets::IconName::Keyboard),
        (Self::About, assets::IconName::Info),
    ];

    fn label(self) -> &'static str {
        tr(match self {
            Self::Preferences => "偏好设置",
            Self::Shortcuts => "快捷键",
            Self::About => "关于",
            Self::Models => "模型管理",
        })
    }
}

pub(super) fn settings_cards() -> Div {
    div().flex().flex_col().gap_5()
}

pub(super) fn settings_card(p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_4()
        .p_5()
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(p.panel)
}

pub(super) fn settings_card_title(title: impl Into<SharedString>) -> Div {
    div()
        .text_size(ui_px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title.into())
}

fn setting_row(label: &'static str, detail: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(label)))
        .child(
            div()
                .text_size(ui_px(12.))
                .text_color(p.muted)
                .child(detail.into()),
        )
}

fn setting_slider_label(label: &'static str, value: String, p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(label)
        .child(div().text_color(p.muted).child(value))
}

impl Workbench {
    pub(super) fn show_api_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_category = SettingsCategory::Preferences;
        self.settings_feedback = None;
        self.scroll_to_api_preferences = true;
        self.select_module(Module::Settings, window, cx);
    }

    pub(super) fn resizable_sidebar(
        &self,
        module: Module,
        sidebar: AnyElement,
        page: AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (width, range) = match module {
            Module::Tools | Module::Settings => {
                (self.workspace.general.sidebar_width, SIDEBAR_WIDTH)
            }
            Module::Database => (
                self.workspace.database_sidebar_width,
                DATABASE_SIDEBAR_WIDTH,
            ),
            Module::Http => (self.workspace.api_sidebar_width, API_SIDEBAR_WIDTH),
            Module::Home => unreachable!("home has no sidebar"),
        };
        let min = *range.start();
        let max = *range.end();
        let tool_sidebar = matches!(module, Module::Tools | Module::Settings);
        h_resizable(("workspace-split", module as usize))
            .when(tool_sidebar, |layout| {
                layout.with_state(&self.tool_sidebar_layout)
            })
            .on_resize(
                cx.listener(move |this, layout: &Entity<ResizableState>, window, cx| {
                    let Some(width) = layout
                        .read(cx)
                        .sizes()
                        .first()
                        .map(|size| size.as_f32().round() as u16)
                    else {
                        return;
                    };
                    let width = width.clamp(min, max);
                    let saved_width = match module {
                        Module::Tools | Module::Settings => {
                            &mut this.workspace.general.sidebar_width
                        }
                        Module::Database => &mut this.workspace.database_sidebar_width,
                        Module::Http => &mut this.workspace.api_sidebar_width,
                        Module::Home => unreachable!("home has no sidebar"),
                    };
                    if *saved_width == width {
                        return;
                    }
                    *saved_width = width;
                    if tool_sidebar {
                        this.appearance_controls.width.update(cx, |slider, cx| {
                            slider.set_value(f32::from(width), window, cx);
                        });
                    }
                    this.save_appearance_slider(true, window, cx);
                }),
            )
            .child(
                resizable_panel()
                    .size(px(f32::from(width)))
                    .size_range(px(f32::from(min))..px(f32::from(max)))
                    .when(module == Module::Http, |panel| panel.fixed())
                    .child(sidebar),
            )
            .child(resizable_panel().child(page))
            .into_any_element()
    }

    pub(super) fn settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let page = self.settings_page(p, cx);
        let navigation = self.settings_navigation(p, cx);
        div()
            .id("settings-workspace")
            .test_support()
            .size_full()
            .child(self.resizable_sidebar(Module::Settings, navigation, page, cx))
            .into_any_element()
    }

    fn settings_navigation(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("settings-navigation")
            .test_support()
            .size_full()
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
                    .text_size(ui_px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("设置")),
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
                                    .child(Icon::new(icon).size(px(16.)).flex_none())
                                    .child(
                                        div()
                                            .id("settings-category-label")
                                            .test_support()
                                            .min_w_0()
                                            .text_ellipsis()
                                            .child(category.label()),
                                    ),
                            )
                            .selected(self.settings_category == category)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.settings_category = category;
                                if category == SettingsCategory::Preferences {
                                    this.preferences_scroll.set_offset(Default::default());
                                }
                                if this.shortcut_recorder.take().is_some() {
                                    this.focus.focus(window, cx);
                                }
                                this.settings_feedback = None;
                                cx.notify();
                            }))
                    }),
            )
            .into_any_element()
    }

    fn settings_page(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let category = self.settings_category;
        let header = div()
            .id("settings-page-header")
            .test_support()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pb_4()
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .id("settings-page-title")
                    .test_support()
                    .text_size(ui_px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(category.label()),
            )
            .when(category == SettingsCategory::Shortcuts, |row| {
                row.child(
                    Button::new("settings-shortcuts-reset")
                        .small()
                        .label(tr("恢复默认"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_shortcuts(Shortcuts::default(), window, cx)
                        })),
                )
            });
        let column_item =
            |content: AnyElement| div().flex_none().w_full().max_w(px(1100.)).child(content);
        let pane = div()
            .id(("settings-content", category as usize))
            .test_support()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .px_6()
            .py_5()
            .bg(p.background)
            .child(column_item(header.into_any_element()));
        match category {
            SettingsCategory::Preferences => pane
                .track_scroll(&self.preferences_scroll)
                .child(column_item(self.general_settings(p, cx)))
                .child(column_item(self.api_settings_view(p, cx)))
                .child(column_item(self.storage_settings(p, cx)))
                .when(
                    std::mem::take(&mut self.scroll_to_api_preferences),
                    |pane| {
                        let scroll = self.preferences_scroll.clone();
                        pane.on_prepaint(move |_, window, _| {
                            // The scroll handle knows the viewport once the page has been laid out.
                            scroll.scroll_to_top_of_item(2);
                            window.request_animation_frame();
                        })
                    },
                ),
            SettingsCategory::Models => pane.child(column_item(self.models_settings(p, cx))),
            SettingsCategory::Shortcuts => pane.child(column_item(self.shortcut_settings(p, cx))),
            SettingsCategory::About => pane.child(column_item(self.about_settings(p, cx))),
        }
        .into_any_element()
    }

    fn general_settings(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let preferences = self.workspace.general;
        let controls = &self.appearance_controls;
        let theme = tr("外观主题");
        let language = tr("界面语言");
        let width = tr("工具与设置侧栏宽度");
        let scale = tr("界面字号");
        settings_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(settings_card_title(tr("界面与外观")))
                    .child(
                        Button::new("settings-general-reset")
                            .small()
                            .label(tr("恢复默认"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.reset_general(window, cx)),
                            ),
                    ),
            )
            .child(div().text_color(p.muted).child(tr("设置修改后自动保存。")))
            .child(
                div()
                    .flex()
                    .gap_6()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div().flex().flex_col().gap_2().child(theme).child(
                                    Select::new(&controls.theme)
                                        .id("settings-theme")
                                        .accessibility_label(theme)
                                        .h(ui_px(34.))
                                        .w_full(),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(setting_slider_label(
                                        width,
                                        format!("{} px", preferences.sidebar_width),
                                        p,
                                    ))
                                    .child(
                                        Slider::new(&controls.width)
                                            .accessibility_label(width)
                                            .bg(p.accent)
                                            .text_color(p.accent),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div().flex().flex_col().gap_2().child(language).child(
                                    Select::new(&controls.language)
                                        .id("settings-language")
                                        .accessibility_label(language)
                                        .h(ui_px(34.))
                                        .w_full(),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(setting_slider_label(
                                        scale,
                                        format!("{}%", preferences.font_scale),
                                        p,
                                    ))
                                    .child(
                                        Slider::new(&controls.scale)
                                            .accessibility_label(scale)
                                            .bg(p.accent)
                                            .text_color(p.accent),
                                    )
                                    .child(self.font_presets(p, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn storage_settings(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let directory = self.store.data_directory().display().to_string();
        let database = self.store.path().display().to_string();
        settings_card(p)
            .id("settings-storage")
            .test_support()
            .child(settings_card_title(tr("数据与存储")))
            .child(setting_row("当前数据目录", directory.clone(), p))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("settings-change-data-directory")
                            .small()
                            .primary()
                            .label(tr(if self.moving_storage {
                                "正在复制工作区…"
                            } else {
                                "更改数据目录…"
                            }))
                            .disabled(self.moving_storage || !self.store.can_move())
                            .on_click(cx.listener(Self::choose_data_directory)),
                    )
                    .child(
                        Button::new("settings-copy-directory-path")
                            .small()
                            .icon(Icon::new(assets::IconName::Copy))
                            .label(tr("复制目录路径"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(directory.clone()));
                            }),
                    ),
            )
            .when_some(self.storage_feedback.as_ref(), |page, (message, error)| {
                page.child(
                    div()
                        .text_color(if *error {
                            rgb(0xe36b6b).into()
                        } else {
                            p.muted
                        })
                        .child(message.clone()),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_t_1()
                    .border_color(p.border)
                    .pt_4()
                    .child(setting_row("工作区 SQLite 数据库", database.clone(), p))
                    .child(
                        Button::new("settings-copy-workspace-path")
                            .self_start()
                            .small()
                            .label(tr("复制路径"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(database.clone()));
                            }),
                    ),
            )
            .into_any_element()
    }

    fn choose_data_directory(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected = dialogs::open_directory(tr("选择数据目录"), cx);
        cx.spawn_in(window, async move |view, cx| {
            let directory = match selected.await {
                Ok(Some(directory)) => directory,
                Ok(None) => return,
                Err(error) => {
                    let _ = view.update_in(cx, |this, _, cx| {
                        this.storage_feedback =
                            Some((format!("{}：{error:#}", tr("无法选择数据目录")), true));
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(answer) = view.update_in(cx, |_, window, cx| {
                dialogs::confirm(
                    tr("更改数据目录"),
                    format!(
                        "{}\n{}",
                        directory.display(),
                        tr("校验通过后立即切换，原目录中的数据会保留。")
                    ),
                    Some(tr("取消")),
                    tr("复制并切换"),
                    window,
                    cx,
                )
            }) else {
                return;
            };
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.move_data_directory(directory, window, cx)
                });
            }
        })
        .detach();
    }

    fn move_data_directory(
        &mut self,
        directory: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.moving_storage {
            return;
        }
        let operation = self
            .save_workspace(self.database.snapshot())
            .and_then(|()| self.store.prepare_move(directory));
        let operation = match operation {
            Ok(operation) => operation,
            Err(error) => {
                self.storage_feedback =
                    Some((format!("{}：{error:#}", tr("更改数据目录失败")), true));
                cx.notify();
                return;
            }
        };
        self.moving_storage = true;
        self.storage_feedback = None;
        cx.spawn_in(window, async move |view, cx| {
            let result = cx.background_spawn(async move { operation() }).await;
            let _ = view.update_in(cx, |this, _, cx| {
                this.moving_storage = false;
                this.storage_feedback = Some(match result {
                    Ok(Some(store)) => {
                        this.store = store;
                        (tr("已切换数据目录，原目录的数据已保留。").into(), false)
                    }
                    Ok(None) => (tr("所选目录已经在使用。").into(), false),
                    Err(error) => (format!("{}：{error:#}", tr("更改数据目录失败")), true),
                });
                this.persist(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn font_presets(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        div().flex().flex_wrap().justify_between().gap_1().children(
            FONT_STOPS
                .into_iter()
                .zip(["小", "标准", "大", "特大", "超大"])
                .enumerate()
                .map(|(index, (percent, label))| {
                    let selected = self.workspace.general.font_scale == percent;
                    Button::new(("settings-font-preset", index))
                        .small()
                        .ghost()
                        .px_0()
                        .toggled(selected)
                        .accessibility_label(tr(label))
                        .child(
                            div()
                                .text_size(px(13. * f32::from(percent) / 100.))
                                .text_color(if selected { p.accent } else { p.muted })
                                .child(tr(label)),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.scale_interface(percent, window, cx);
                            this.appearance_controls.scale.update(cx, |slider, cx| {
                                slider.set_value(font_position(percent), window, cx);
                            });
                            this.persist(cx);
                        }))
                }),
        )
    }

    fn save_appearance_slider(&mut self, released: bool, window: &Window, cx: &mut Context<Self>) {
        if released {
            self.autosave = None;
            self.persist(cx);
        } else {
            self.schedule_save(window, cx);
        }
        cx.notify();
    }

    fn resize_tool_sidebar(&mut self, width: u16, cx: &mut Context<Self>) {
        if self.workspace.general.sidebar_width == width {
            return;
        }
        self.workspace.general.sidebar_width = width;
        self.tool_sidebar_layout.update(cx, |state, cx| {
            *state = ResizableState::default();
            cx.notify();
        });
    }

    fn scale_interface(&mut self, percent: u16, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.general.font_scale == percent {
            return;
        }
        self.workspace.general.font_scale = percent;
        let mut preferences = self.workspace.general;
        if self.workspace.follow_system_theme {
            preferences.palette = None;
        }
        display::activate(preferences);
        apply_theme(self.workspace.dark, window, cx);
        cx.notify();
    }

    fn set_interface_language(
        &mut self,
        language: Language,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.general.language == language {
            return;
        }
        self.workspace.general.language = language;
        self.refresh_translated_inputs(window, cx);
        self.persist(cx);
        cx.notify();
    }

    fn refresh_translated_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut preferences = self.workspace.general;
        if self.workspace.follow_system_theme {
            preferences.palette = None;
        }
        display::activate(preferences);
        self.appearance_controls.theme.update(cx, |state, cx| {
            state.set_items(AppearanceControls::theme_labels(), window, cx);
            state.set_selected_index(
                Some(AppearanceControls::theme_index(&self.workspace)),
                window,
                cx,
            );
        });
        self.appearance_controls.language.update(cx, |state, cx| {
            state.set_selected_index(
                Some(AppearanceControls::language_index(preferences.language)),
                window,
                cx,
            );
        });
        self.search.update(cx, |input, cx| {
            input.set_placeholder(tr("搜索工具…"), window, cx)
        });
        self.home_search.update(cx, |input, cx| {
            input.set_placeholder(tr("搜索工具，例如 JSON、Base64、文本比较"), window, cx)
        });
        self.refresh_model_localization(window, cx);
        self.refresh_api_localization(window, cx);
    }

    fn reset_general(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let defaults = GeneralPreferences::default();
        self.resize_tool_sidebar(defaults.sidebar_width, cx);
        self.scale_interface(defaults.font_scale, window, cx);
        self.workspace.general.language = defaults.language;
        self.refresh_translated_inputs(window, cx);
        self.set_theme_preference(None, window, cx);
        self.appearance_controls.width.update(cx, |slider, cx| {
            slider.set_value(f32::from(defaults.sidebar_width), window, cx)
        });
        self.appearance_controls.scale.update(cx, |slider, cx| {
            slider.set_value(font_position(defaults.font_scale), window, cx)
        });
        self.persist(cx);
        cx.notify();
    }
}
