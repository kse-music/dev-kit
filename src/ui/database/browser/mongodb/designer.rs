use super::*;
use crate::ui::database::browser::designer::{
    designer_header, designer_tab, designer_tabs, designer_toolbar,
};
use ::mongodb::bson::Bson;
use devkit::database::catalog::mongo::{
    CollectionDesignChanges, CollectionIndex, CollectionValidation,
};
use std::collections::BTreeSet;

mod creation;
mod validation;
pub(in crate::ui::database::browser) use creation::NewCollectionDraft;

pub(in crate::ui::database::browser) const SAMPLE_PART: usize = 7;
const PARTS: [&str; 7] = [
    "索引",
    "验证",
    "存储引擎",
    "索引选项",
    "集合选项",
    "排序规则",
    "脚本预览",
];

#[derive(Clone, PartialEq, Eq)]
enum IndexSelection {
    Existing(String),
    Added(usize),
}

struct IndexRow {
    name: Entity<InputState>,
    keys: Entity<InputState>,
    unique: bool,
    sparse: bool,
    background: bool,
    expire_after: Entity<InputState>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum IndexColumn {
    #[default]
    Name,
    Keys,
}

const INDEX_COLUMNS: [(IndexColumn, &str, f32); 2] = [
    (IndexColumn::Name, "名称", 250.),
    (IndexColumn::Keys, "键", 250.),
];

impl IndexColumn {
    fn input(self, row: &IndexRow) -> &Entity<InputState> {
        match self {
            Self::Name => &row.name,
            Self::Keys => &row.keys,
        }
    }
}

pub(in crate::ui::database::browser) struct CollectionDesigner {
    original: CollectionValidation,
    rule: Entity<EditorState>,
    storage: Entity<EditorState>,
    index_defaults: Entity<EditorState>,
    rule_dirty: bool,
    level: String,
    action: String,
    preimages: Option<(bool, bool)>,
    schema_text: bool,
    schema_selection: Option<String>,
    indexes: Vec<IndexRow>,
    drop_indexes: BTreeSet<String>,
    selected: Option<IndexSelection>,
    index_column: IndexColumn,
    pub(super) needs_refresh: bool,
    _subscription: Subscription,
}

impl CollectionDesigner {
    pub(in crate::ui::database::browser) fn new(
        options: &Value,
        preimages_supported: bool,
        token: u64,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let original = CollectionValidation::from_options(options);
        let schema_text = !options.is_null() && options["validator"].get("$jsonSchema").is_none();
        let preimages = options["changeStreamPreAndPostImages"]["enabled"]
            .as_bool()
            .unwrap_or(false);
        let rule = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .default_value(original.rule.clone())
        });
        let subscription = cx.subscribe(&rule, move |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let rule = input.read(cx).value();
                for table in this
                    .database
                    .connections
                    .iter_mut()
                    .flat_map(|c| &mut c.browse.tabs.tables)
                {
                    if table.token == token
                        && let Some(design) = &mut table.mongo_designer
                        && design.rule == input
                    {
                        design.rule_dirty = rule.as_ref() != design.original.rule;
                        break;
                    }
                }
                cx.notify();
            }
        });
        let config_editor = |key: &str, window: &mut Window, cx: &mut Context<Workbench>| {
            let value = options.get(key).map(pretty).unwrap_or_default();
            cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("json")
                    .default_value(value)
            })
        };
        Self {
            level: original.level.clone(),
            action: original.action.clone(),
            preimages: preimages_supported.then_some((preimages, preimages)),
            schema_text,
            schema_selection: None,
            original,
            rule,
            storage: config_editor("storageEngine", window, cx),
            index_defaults: config_editor("indexOptionDefaults", window, cx),
            rule_dirty: false,
            indexes: Vec::new(),
            drop_indexes: BTreeSet::new(),
            selected: None,
            index_column: IndexColumn::Name,
            needs_refresh: false,
            _subscription: subscription,
        }
    }

    pub(in crate::ui::database::browser) fn dirty(&self) -> bool {
        self.rule_dirty
            || self.level != self.original.level
            || self.action != self.original.action
            || self
                .preimages
                .is_some_and(|(original, enabled)| original != enabled)
            || !self.indexes.is_empty()
            || !self.drop_indexes.is_empty()
    }

    fn changes(&self, cx: &App) -> CollectionDesignChanges {
        let edited = CollectionValidation {
            rule: self.rule.read(cx).value().to_string(),
            level: self.level.clone(),
            action: self.action.clone(),
        };
        CollectionDesignChanges {
            validation: (self.original != edited).then(|| (self.original.clone(), edited)),
            preimages: self
                .preimages
                .filter(|(original, enabled)| original != enabled),
            add_indexes: self
                .indexes
                .iter()
                .map(|index| CollectionIndex {
                    name: index.name.read(cx).value().trim().to_owned(),
                    keys: index.keys.read(cx).value().to_string(),
                    unique: index.unique,
                    sparse: index.sparse,
                    background: index.background,
                    expire_after: index.expire_after.read(cx).value().to_string(),
                })
                .collect(),
            drop_indexes: self.drop_indexes.clone(),
        }
    }
}

impl TableTarget {
    pub(super) fn mongo_structure_item(
        &self,
        view: &WeakEntity<Workbench>,
        connection: &DatabaseConnection,
        part: usize,
        title: &'static str,
        icon: assets::IconName,
    ) -> PopupMenuItem {
        let target = self.clone();
        let disabled = part != SAMPLE_PART && !connection.mongo_collection_can_change(&self.table);
        tree_menu_item(view, title, icon, move |this, window, cx| {
            target.open_mongo_structure(this, part, window, cx);
        })
        .disabled(disabled)
    }

    pub(in crate::ui::database::browser) fn open_mongo_structure(
        &self,
        workbench: &mut Workbench,
        part: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = self.connection(&workbench.database) else {
            return;
        };
        if part != SAMPLE_PART && !connection.mongo_collection_can_change(&self.table) {
            return;
        }
        workbench.database.active = Some(self.connection.clone());
        workbench.database.selected_group = None;
        workbench.database_actions().open_database_table_mode(
            self.connection.clone(),
            self.table.clone(),
            TableMode::Structure,
            window,
            cx,
        );
        if let Some(table) = workbench
            .database
            .active_database_table_mut()
            .filter(|table| table.object == self.table && table.mode == TableMode::Structure)
        {
            table.structure_index = part;
            table.grid.read(cx).focus_handle(cx).focus(window, cx);
            table.refresh_grid(cx);
            cx.notify();
        }
    }
}

impl DatabaseState {
    fn active_collection_design(&mut self, token: u64) -> Option<&mut CollectionDesigner> {
        let i = self.connection_index(self.active.as_deref()?)?;
        let browse = &mut self.connections[i].browse;
        if let DatabasePage::NewCollection(key) = browse.tabs.page {
            let draft = browse.tabs.new_collections.get_mut(&key)?;
            return (key as u64 == token && !draft.saving).then_some(&mut draft.design);
        }
        let table = browse.tabs.active_table_mut()?;
        if table.token != token || table.busy() || table.mode != TableMode::Structure {
            return None;
        }
        table.mongo_designer.as_mut()
    }
}

impl DatabaseActions<'_> {
    fn submit_collection_design(
        &mut self,
        target: TableTarget,
        changes: CollectionDesignChanges,
        close_after_save: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let operation = Operation::SaveCollectionDesign {
            table: target.table.clone(),
            changes,
        };
        if let Err(error) = self.run_mongo_design_save(
            target,
            operation,
            "保存集合设计",
            close_after_save,
            window,
            cx,
        ) {
            if let Some(table) = self.database.active_database_table_mut() {
                table.error = Some(format!("{error:#}"));
            }
            cx.notify();
        }
    }

    pub(in crate::ui::database::browser) fn save_collection_design(
        &mut self,
        target: TableTarget,
        token: u64,
        close_after_save: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(design) = self
            .database
            .active_collection_design(token)
            .filter(|design| !design.needs_refresh)
        else {
            return;
        };
        let changes = design.changes(cx);
        match changes.commands(&target.table) {
            Ok(commands) if commands.is_empty() => {
                if close_after_save {
                    let owner = self.database.index().unwrap();
                    let browse = &mut self.database.connections[owner].browse;
                    browse
                        .tabs
                        .remove_table_tab(browse.tabs.active_table_index().unwrap());
                    self.database.focus(window, cx);
                    cx.notify();
                }
                return;
            }
            Ok(_) => {}
            Err(error) => {
                self.database.active_database_table_mut().unwrap().error =
                    Some(format!("{error:#}"));
                cx.notify();
                return;
            }
        }
        if changes.drop_indexes.is_empty() {
            self.submit_collection_design(target, changes, close_after_save, window, cx);
            return;
        }
        let names = changes
            .drop_indexes
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("、");
        let answer = dialogs::confirm(
            "保存集合设计",
            format!("将删除索引 {names}。"),
            Some("取消"),
            "保存并删除",
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await.unwrap_or(false) {
                let _ = view.update_in(cx, |this, window, cx| {
                    if this
                        .database
                        .active_collection_design(token)
                        .is_some_and(|design| {
                            !design.needs_refresh && design.changes(cx) == changes
                        })
                    {
                        this.database_actions().submit_collection_design(
                            target,
                            changes,
                            close_after_save,
                            window,
                            cx,
                        );
                    }
                });
            }
        })
        .detach();
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui::database::browser) fn mongo_collection_designer(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        self.mongo_design_center(
            TableTarget::new(connection, &table.object),
            Some(table),
            None,
            cx,
        )
    }

    fn mongo_design_center(
        &self,
        target: TableTarget,
        table: Option<&TablePage>,
        draft: Option<(usize, &NewCollectionDraft)>,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let palette = Palette::new(self.dark);
        let part = draft.map_or_else(|| table.unwrap().structure_index, |(_, d)| d.part);
        let token = draft.map_or_else(|| table.unwrap().token, |(key, _)| key as u64);
        let connection = target.connection(self.database).unwrap();
        let shortcut_target = target.clone();
        let save_target = target.clone();
        let design = draft
            .map(|(_, d)| &d.design)
            .or_else(|| table.and_then(|t| t.mongo_designer.as_ref()));
        let dirty = draft.map_or_else(
            || design.is_some_and(CollectionDesigner::dirty),
            |(_, d)| d.edited(cx),
        );
        let focus = draft.map_or_else(
            || table.unwrap().grid.read(cx).focus_handle(cx),
            |(_, d)| d.focus.clone(),
        );
        let busy = draft.map_or_else(|| table.unwrap().busy(), |(_, d)| d.saving);
        let editable = !busy
            && target.available(connection, true)
            && (draft.is_some() || connection.mongo_collection_can_change(&target.table))
            && design.is_some_and(|design| !design.needs_refresh);
        let tab_focus = focus.clone();
        let new_key = draft.map(|(key, _)| key);
        let error = draft.map_or_else(|| table.unwrap().error.as_ref(), |(_, d)| d.error.as_ref());
        let options = table.and_then(|table| table.mongo_options.as_ref());
        let index_data =
            table.and_then(|table| table.structure.as_ref().map(|(_, indexes)| indexes));
        let tabs =
            designer_tabs(palette).children(PARTS.iter().enumerate().map(|(index, title)| {
                let focus = tab_focus.clone();
                designer_tab(palette, index, title, index == part).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if let Some(key) = new_key {
                            let Some(draft) = this.database.active_new_collection_mut(key) else {
                                return;
                            };
                            draft.part = index;
                        } else if let Some(table) = this
                            .database
                            .active_database_table_mut()
                            .filter(|t| t.token == token)
                        {
                            table.structure_index = index;
                        } else {
                            return;
                        }
                        focus.focus(window, cx);
                        cx.notify();
                    },
                ))
            }));
        let can_save = editable && (dirty || new_key.is_some());
        let toolbar = designer_toolbar(palette)
            .child(
                Button::new("mongo-design-save")
                    .small()
                    .ghost()
                    .icon(action_icon(assets::IconName::Save, can_save))
                    .label(tr("保存"))
                    .disabled(!can_save)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(key) = new_key {
                            this.database_actions().prompt_new_collection_name(
                                &save_target,
                                key,
                                false,
                                window,
                                cx,
                            );
                        } else {
                            this.database_actions().save_collection_design(
                                save_target.clone(),
                                token,
                                false,
                                window,
                                cx,
                            );
                        }
                    })),
            )
            .when_some(design.filter(|_| part == 0), |bar, design| {
                bar.child(self.mongo_index_actions(
                    token,
                    design,
                    editable && (new_key.is_some() || index_data.is_some()),
                    cx,
                ))
            })
            .when_some(design.filter(|_| part == 1), |bar, design| {
                bar.child(self.mongo_schema_actions(
                    token,
                    design,
                    editable && !system_database(&shortcut_target.table.database),
                    cx,
                ))
            });
        let root = div()
            .id(("module-workspace", Module::Database as usize))
            .test_support()
            .key_context("MongoCollectionDesigner")
            .track_focus(&focus)
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(palette.panel)
            .on_action(cx.listener(move |this, _: &SaveDatabaseQuery, window, cx| {
                if let Some(key) = new_key {
                    this.database_actions().prompt_new_collection_name(
                        &shortcut_target,
                        key,
                        false,
                        window,
                        cx,
                    );
                } else {
                    this.database_actions().save_collection_design(
                        shortcut_target.clone(),
                        token,
                        false,
                        window,
                        cx,
                    );
                }
            }))
            .child(self.database_pages(cx))
            .child(toolbar)
            .child(tabs)
            .when_some(error, |body, error| {
                body.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_color(rgb(0xbd5555))
                        .child(error.clone()),
                )
            });
        let Some(design) = design else {
            return root
                .child(
                    div()
                        .p_3()
                        .child(match options {
                            Some(Err(error)) => error.clone(),
                            _ if busy => "正在读取集合设计…".into(),
                            _ => "集合设计属性不可用".into(),
                        })
                        .when(
                            !busy && (error.is_some() || matches!(options, Some(Err(_)))),
                            |body| {
                                body.child(
                                    Button::new("mongo-design-retry")
                                        .small()
                                        .label(tr("重试"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.database_actions()
                                                .refresh_database_table(0, window, cx);
                                        })),
                                )
                            },
                        ),
                )
                .into_any_element();
        };
        let body = div()
            .id("mongo-collection-designer")
            .test_support()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .text_size(ui_px(12.))
            .when(part != 0, |body| body.overflow_y_scroll())
            .when(matches!(part, 1 | 2 | 3 | 6), |body| body.p_2());
        let empty = Value::Null;
        let options = options
            .and_then(|options| options.as_ref().ok())
            .unwrap_or(&empty);
        let creation = draft.map(|(_, d)| &d.options);
        let content = match part {
            0 => self.mongo_designer_indexes(
                token,
                index_data,
                focus,
                design,
                editable && (creation.is_some() || index_data.is_some()),
                &palette,
                cx,
            ),
            1 => self.mongo_designer_validation(
                token,
                &target.table.database,
                design,
                editable,
                &palette,
                cx,
            ),
            2 => option_document(
                "mongo-design-storage",
                "存储引擎配置",
                &design.storage,
                editable && creation.is_some(),
            ),
            3 => option_document(
                "mongo-design-index-options",
                "索引默认选项",
                &design.index_defaults,
                editable && creation.is_some(),
            ),
            4 => self.mongo_collection_options(
                new_key,
                creation,
                options,
                token,
                design
                    .preimages
                    .filter(|_| !system_database(&target.table.database)),
                editable,
                &palette,
                cx,
            ),
            5 => self.mongo_collation_options(
                new_key,
                creation,
                &options["collation"],
                editable,
                &palette,
                cx,
            ),
            _ => {
                let commands = match draft {
                    Some((_, draft)) => draft
                        .plan(cx)
                        .and_then(|plan| plan.commands(&draft.preview_target())),
                    None => design.changes(cx).commands(&target.table),
                };
                let preview = commands.map(|commands| {
                    let database =
                        serde_json::to_string(&target.table.database).expect("JSON string");
                    commands
                        .into_iter()
                        .map(|doc| {
                            let json = pretty(&Bson::Document(doc).into_canonical_extjson());
                            format!(
                                "db.getSiblingDB({database}).runCommand(EJSON.deserialize({json}));"
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n")
                });
                let script = preview.as_ref().ok().cloned().unwrap_or_default();
                let detail = match preview {
                    Ok(script) if script.is_empty() => "暂无待保存的设计改动".into(),
                    Ok(script) => script,
                    Err(error) => format!("{error:#}"),
                };
                div()
                    .id("mongo-design-script")
                    .test_support()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        Button::new("mongo-copy-design-script")
                            .small()
                            .ghost()
                            .self_start()
                            .label(tr("复制"))
                            .disabled(script.is_empty())
                            .on_click({
                                let script = script.clone();
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        script.clone(),
                                    ));
                                }
                            }),
                    )
                    .child(div().font_family("Consolas").child(detail))
                    .into_any_element()
            }
        };
        root.child(body.child(content)).into_any_element()
    }

    fn mongo_designer_validation(
        &self,
        token: u64,
        database: &str,
        design: &CollectionDesigner,
        editable: bool,
        palette: &Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let editable = editable && !system_database(database);
        let field =
            |level: bool, current: &str, choices: &[&'static str], cx: &mut Context<Workbench>| {
                let view = cx.entity().downgrade();
                let options = choices.to_vec();
                let id = if level {
                    "mongo-validation-level"
                } else {
                    "mongo-validation-action"
                };
                Button::new(id)
                    .small()
                    .label(current.to_owned())
                    .disabled(!editable)
                    .dropdown_menu(move |mut menu, _, _| {
                        for choice in &options {
                            let choice = *choice;
                            menu = menu.item(tree_menu_item(
                                &view,
                                choice,
                                assets::IconName::Check,
                                move |this, _, cx| {
                                    if let Some(design) = this
                                        .database
                                        .active_collection_design(token)
                                        .filter(|design| !design.needs_refresh)
                                    {
                                        if level {
                                            design.level = choice.into();
                                        } else {
                                            design.action = choice.into();
                                        }
                                        cx.notify();
                                    }
                                },
                            ));
                        }
                        menu
                    })
            };
        div()
            .id("mongo-design-validation")
            .test_support()
            .flex()
            .flex_col()
            .gap_2()
            .child(property(
                "验证级别",
                field(true, &design.level, &["off", "strict", "moderate"], cx),
                palette,
            ))
            .child(property(
                "验证失败时",
                field(false, &design.action, &["error", "warn", "errorAndLog"], cx),
                palette,
            ))
            .child(self.mongo_schema_editor(token, design, editable, palette, cx))
            .into_any_element()
    }

    fn mongo_index_actions(
        &self,
        token: u64,
        design: &CollectionDesigner,
        writable: bool,
        cx: &mut Context<Workbench>,
    ) -> Div {
        let add = Button::new("mongo-create-index")
            .small()
            .ghost()
            .icon(action_icon(assets::IconName::CirclePlus, writable))
            .label(tr("添加索引"))
            .disabled(!writable)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.database_actions()
                    .append_mongo_index(token, IndexColumn::Name, window, cx);
            }));
        let selected = design.selected.clone();
        let can_remove = selected.as_ref().is_some_and(|selection| match selection {
            IndexSelection::Added(_) => true,
            IndexSelection::Existing(name) => name != "_id_",
        });
        let undo = matches!(&selected, Some(IndexSelection::Existing(name)) if design.drop_indexes.contains(name));
        let remove = Button::new("mongo-drop-index")
            .small()
            .ghost()
            .icon(action_icon(
                if undo {
                    assets::IconName::Undo2
                } else {
                    assets::IconName::CircleMinus
                },
                writable && can_remove,
            ))
            .label(if undo { "撤销删除" } else { "删除索引" })
            .disabled(!writable || !can_remove)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(design) = this
                    .database
                    .active_collection_design(token)
                    .filter(|design| !design.needs_refresh)
                {
                    match &design.selected {
                        Some(IndexSelection::Existing(name)) if name != "_id_" => {
                            if !design.drop_indexes.remove(name) {
                                design.drop_indexes.insert(name.clone());
                            }
                        }
                        Some(IndexSelection::Added(index)) => {
                            design.indexes.remove(*index);
                            design.selected = None;
                        }
                        _ => {}
                    }
                    cx.notify();
                }
            }));
        div().flex().child(add).child(remove)
    }
}

impl DatabaseActions<'_> {
    fn append_mongo_index(
        &mut self,
        token: u64,
        column: IndexColumn,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(design) = self
            .database
            .active_collection_design(token)
            .filter(|d| !d.needs_refresh)
        else {
            return;
        };
        let row = IndexRow {
            name: cx.new(|cx| InputState::new(window, cx)),
            keys: cx.new(|cx| InputState::new(window, cx).placeholder("{\"field\": 1}")),
            unique: false,
            sparse: false,
            background: false,
            expire_after: cx.new(|cx| InputState::new(window, cx)),
        };
        column
            .input(&row)
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        design.selected = Some(IndexSelection::Added(design.indexes.len()));
        design.index_column = column;
        design.indexes.push(row);
        cx.notify();
    }
}

impl DatabaseView<'_> {
    fn mongo_designer_indexes(
        &self,
        token: u64,
        existing: Option<&ResultSet>,
        focus: FocusHandle,
        design: &CollectionDesigner,
        writable: bool,
        palette: &Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        use gpui_kit::component::checkbox::Checkbox;
        let name_column =
            existing.and_then(|indexes| indexes.columns.iter().position(|name| name == "name"));
        let key_column =
            existing.and_then(|indexes| indexes.columns.iter().position(|name| name == "key"));
        let row = |selection: &IndexSelection| {
            let selected = design.selected.as_ref() == Some(selection);
            let selection = selection.clone();
            let focus = focus.clone();
            div()
                .flex()
                .h(px(24.))
                .border_b_1()
                .border_color(palette.border)
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .h_full()
                        .cursor_pointer()
                        .border_r_1()
                        .border_color(palette.border)
                        .when(selected, |marker| marker.bg(palette.tint))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                if let Some(design) = this.database.active_collection_design(token)
                                {
                                    design.selected = Some(selection.clone());
                                    design.index_column = IndexColumn::Name;
                                    focus.focus(window, cx);
                                    cx.notify();
                                }
                            }),
                        ),
                )
        };
        let cell = |selection: IndexSelection,
                    column: IndexColumn,
                    width,
                    id: (&'static str, usize),
                    text: String| {
            let selected =
                design.selected.as_ref() == Some(&selection) && design.index_column == column;
            let input = match selection {
                IndexSelection::Added(index) if selected && writable => {
                    Some(column.input(&design.indexes[index]))
                }
                _ => None,
            };
            let cell = div()
                .id(id)
                .test_support()
                .w(px(width))
                .h_full()
                .flex_none()
                .flex()
                .items_center()
                .border_r_1()
                .border_color(palette.border);
            if let Some(input) = input {
                return cell
                    .bg(palette.tint)
                    .child(Input::new(input).small().appearance(false).h_full());
            }
            let focus = focus.clone();
            cell.px_1()
                .overflow_hidden()
                .cursor_pointer()
                .when(selected, |cell| {
                    cell.bg(rgb(0x096ac7)).text_color(rgb(0xffffff))
                })
                .child(div().min_w_0().text_ellipsis().child(text))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(design) = this.database.active_collection_design(token) {
                        design.selected = Some(selection.clone());
                        design.index_column = column;
                        if let IndexSelection::Added(index) = selection
                            && writable
                        {
                            column
                                .input(&design.indexes[index])
                                .read(cx)
                                .focus_handle(cx)
                                .focus(window, cx);
                        } else {
                            focus.focus(window, cx);
                        }
                        cx.notify();
                    }
                }))
        };
        let header = div()
            .flex()
            .h(px(26.))
            .bg(palette.background)
            .border_b_1()
            .border_color(palette.border)
            .child(
                div()
                    .w(px(14.))
                    .flex_none()
                    .border_r_1()
                    .border_color(palette.border),
            )
            .children(INDEX_COLUMNS.into_iter().enumerate().map(
                |(index, (column, label, width))| {
                    designer_header(*palette, index, label, width, column == design.index_column)
                },
            ));
        let mut grid = div()
            .w(px(14.
                + INDEX_COLUMNS
                    .iter()
                    .map(|(_, _, width)| width)
                    .sum::<f32>()))
            .child(header);
        if let (Some(indexes), Some(name_column), Some(key_column)) =
            (existing, name_column, key_column)
        {
            for (position, values) in indexes.rows.iter().enumerate() {
                let name = values[name_column].text();
                let keys = values[key_column].text();
                let selection = IndexSelection::Existing(name.clone());
                grid = grid.child(
                    row(&selection)
                        .id(("mongo-saved-index", position))
                        .test_support()
                        .when(design.drop_indexes.contains(&name), |row| row.opacity(0.48))
                        .child(cell(
                            selection.clone(),
                            IndexColumn::Name,
                            INDEX_COLUMNS[0].2,
                            ("mongo-saved-index-name", position),
                            name,
                        ))
                        .child(cell(
                            selection,
                            IndexColumn::Keys,
                            INDEX_COLUMNS[1].2,
                            ("mongo-saved-index-keys", position),
                            keys,
                        )),
                );
            }
        }
        for (position, index) in design.indexes.iter().enumerate() {
            let selection = IndexSelection::Added(position);
            grid = grid.child(
                row(&selection)
                    .id(("mongo-draft-index", position))
                    .test_support()
                    .child(cell(
                        selection.clone(),
                        IndexColumn::Name,
                        INDEX_COLUMNS[0].2,
                        ("mongo-index-name", position),
                        index.name.read(cx).value().to_string(),
                    ))
                    .child(cell(
                        selection,
                        IndexColumn::Keys,
                        INDEX_COLUMNS[1].2,
                        ("mongo-index-keys", position),
                        index.keys.read(cx).value().to_string(),
                    )),
            );
        }
        if existing.is_none() && design.indexes.is_empty() && writable {
            grid = grid.child(
                div()
                    .flex()
                    .h(px(24.))
                    .pl(px(14.))
                    .border_b_1()
                    .border_color(palette.border)
                    .children(INDEX_COLUMNS.into_iter().map(|(column, _, width)| {
                        div()
                            .id(("mongo-empty-index", column as usize))
                            .w(px(width))
                            .h_full()
                            .border_r_1()
                            .border_color(palette.border)
                            .cursor_text()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.database_actions()
                                    .append_mongo_index(token, column, window, cx);
                            }))
                    })),
            );
        }
        let mut body = div()
            .id("mongo-design-indexes")
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("mongo-design-index-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .child(grid),
            );
        if let Some(IndexSelection::Added(position)) = design.selected {
            let index = &design.indexes[position];
            let toggle = |id,
                          label,
                          checked,
                          field: fn(&mut IndexRow) -> &mut bool,
                          cx: &mut Context<Workbench>| {
                Checkbox::new(id)
                    .label(label)
                    .checked(checked)
                    .disabled(!writable)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        if let Some(design) = this
                            .database
                            .active_collection_design(token)
                            .filter(|design| !design.needs_refresh)
                            && let Some(index) = design.indexes.get_mut(position)
                        {
                            *field(index) = *checked;
                            cx.notify();
                        }
                    }))
            };
            body = body.child(
                div()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_t_1()
                    .border_color(palette.border)
                    .child(toggle(
                        "mongo-index-unique",
                        "唯一索引",
                        index.unique,
                        |i| &mut i.unique,
                        cx,
                    ))
                    .child(toggle(
                        "mongo-index-background",
                        "背景",
                        index.background,
                        |i| &mut i.background,
                        cx,
                    ))
                    .child(toggle(
                        "mongo-index-sparse",
                        "稀疏",
                        index.sparse,
                        |i| &mut i.sparse,
                        cx,
                    ))
                    .child(property(
                        "过期秒数",
                        Input::new(&index.expire_after).small().disabled(!writable),
                        palette,
                    )),
            );
        } else if let (Some(IndexSelection::Existing(selected)), Some(indexes), Some(name_column)) =
            (&design.selected, existing, name_column)
            && let Some(values) = indexes
                .rows
                .iter()
                .find(|row| row[name_column].text() == *selected)
        {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .max_h(px(160.))
                    .id("mongo-index-details")
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(palette.border)
                    .children(
                        indexes
                            .columns
                            .iter()
                            .zip(values)
                            .filter_map(|(key, value)| {
                                (!matches!(key.as_str(), "name" | "key"))
                                    .then(|| property(key, div().child(value.text()), palette))
                            }),
                    ),
            );
        }
        body.into_any_element()
    }
}

fn property(label: &str, value: impl IntoElement, palette: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .min_h(px(32.))
        .border_b_1()
        .border_color(palette.border)
        .child(div().w(px(132.)).flex_none().px_2().child(label.to_owned()))
        .child(
            div()
                .w(px(350.))
                .min_w_0()
                .self_stretch()
                .flex()
                .items_center()
                .px_1()
                .border_r_1()
                .border_color(palette.border)
                .child(value),
        )
}

fn option_document(
    id: &'static str,
    label: &'static str,
    editor: &Entity<EditorState>,
    editable: bool,
) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .size_full()
        .child(
            Editor::new(editor)
                .size_full()
                .readonly(!editable)
                .aria_label(label),
        )
        .into_any_element()
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).expect("valid JSON value")
}

fn design_field_text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| mongo_field_text(value), str::to_owned)
}
