use crate::ui::database::browser::*;
use devkit::database::catalog::{
    mongo::Operation,
    view_editor::{MysqlAlgorithm, SqlView, ViewCheck, ViewOptions},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Definition,
    Advanced,
    Script,
    Result,
}

pub(in crate::ui::database::browser) struct CatalogEditor {
    pub(in crate::ui::database::browser) tab_order: u64,
    pub(in crate::ui::database::browser) table: TableRef,
    class: CatalogClass,
    driver: DriverKind,
    definition: Entity<EditorState>,
    pub(in crate::ui::database::browser) source:
        Option<Entity<SelectState<SearchableVec<SharedString>>>>,
    script: Entity<EditorState>,
    grid: Entity<TableState<ResultGrid>>,
    options: ViewOptions,
    saved_value: (String, String, ViewOptions),
    panel: Panel,
    pub(in crate::ui::database::browser) busy: bool,
    message: String,
    error: bool,
    _subscriptions: Vec<Subscription>,
}

impl CatalogEditor {
    pub(in crate::ui::database::browser) fn focus(&self, w: &mut Window, cx: &mut App) {
        if self.panel == Panel::Definition {
            self.definition.read(cx).focus_handle(cx).focus(w, cx);
        }
    }

    pub(in crate::ui::database::browser) fn dirty(&self, cx: &App) -> bool {
        self.value(cx) != self.saved_value
    }

    pub(in crate::ui::database::browser) fn tab_label(&self, cx: &App) -> String {
        let name = if self.table.name.is_empty() {
            format!("无标题{}", self.class.label())
        } else {
            self.table.name.clone()
        };
        if self.dirty(cx) {
            format!("{name} *")
        } else {
            name
        }
    }

    fn value(&self, cx: &App) -> (String, String, ViewOptions) {
        (
            self.definition.read(cx).value().to_string(),
            self.source
                .as_ref()
                .and_then(|s| s.read(cx).selected_value())
                .map_or_else(String::new, ToString::to_string),
            self.options,
        )
    }

    fn sql_view(&self, query: String) -> SqlView {
        SqlView {
            query,
            materialized: self.class == CatalogClass::MaterializedView,
            options: self.options,
        }
    }

    fn script_text(&self, cx: &App) -> anyhow::Result<String> {
        let replace = !self.table.name.is_empty();
        let mut table = self.table.clone();
        if !replace {
            table.name = format!("{}名称", self.class.label());
        }
        let (query, source, _) = self.value(cx);
        if self.driver != DriverKind::Mongodb {
            return self
                .sql_view(query)
                .create_sql(self.driver, &table, replace);
        }
        if self.class == CatalogClass::Function {
            let value = serde_json::json!({"$code": query});
            return Ok(serde_json::to_string_pretty(&if replace {
                serde_json::json!({"update":"system.js","updates":[{"q":{"_id":table.name},"u":{"$set":{"value":value}}}]})
            } else {
                serde_json::json!({"insert":"system.js","documents":[{"_id":table.name,"value":value}]})
            })?);
        }
        let pipeline: serde_json::Value = serde_json::from_str(&query)?;
        Ok(serde_json::to_string_pretty(&serde_json::json!({
            (if replace { "collMod" } else { "create" }): table.name,
            "viewOn": source.trim(), "pipeline": pipeline
        }))?)
    }
}

impl DatabaseActions<'_> {
    pub(in crate::ui::database::browser) fn open_catalog_editor(
        &mut self,
        id: &str,
        table: TableRef,
        class: CatalogClass,
        text: Option<String>,
        source: Option<String>,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &mut self.database.connections[index];
        if !c.main.connected || c.browse.changing_database(&table.database) {
            return;
        }
        let keep = (!table.name.is_empty())
            .then(|| {
                c.browse
                    .catalog_editors
                    .iter()
                    .find(|(_, e)| e.table == table && e.class == class)
                    .map(|(&i, _)| i)
            })
            .flatten();
        let key = if let Some(key) = keep {
            c.browse.catalog_editors.get_mut(&key).unwrap().panel = Panel::Definition;
            key
        } else {
            let driver = c.profile.config.kind();
            let language = match (driver, class) {
                (DriverKind::Mongodb, CatalogClass::Function) => "javascript",
                (DriverKind::Mongodb, _) => "json",
                _ => "sql",
            };
            let text = text.unwrap_or_else(|| match (driver, class) {
                (DriverKind::Mongodb, CatalogClass::Function) => "function () {\n    \n}".into(),
                (DriverKind::Mongodb, _) => "[]".into(),
                _ => String::new(),
            });
            let source_name = source.unwrap_or_default();
            let definition = cx.new(|cx| {
                EditorState::new(w, cx)
                    .language(language)
                    .line_number(true)
                    .default_value(text.clone())
            });
            let source =
                (driver == DriverKind::Mongodb && class == CatalogClass::View).then(|| {
                    let mut names: Vec<SharedString> =
                        Node::find(&c.browse.nodes, &Object::Database(table.database.clone()))
                            .into_iter()
                            .flat_map(|db| &db.children)
                            .filter(|folder| {
                                matches!(
                                    folder.object,
                                    Object::Folder {
                                        section: Section::Collections | Section::Views,
                                        ..
                                    }
                                )
                            })
                            .flat_map(|folder| &folder.children)
                            .filter(|node| {
                                node.object.name() != table.name
                                    && !node.object.name().starts_with("system.")
                            })
                            .map(|node| node.object.name().to_owned().into())
                            .collect();
                    if !source_name.is_empty()
                        && !names.iter().any(|name| name.as_ref() == source_name)
                    {
                        names.push(source_name.clone().into());
                    }
                    names.sort();
                    let selected = names
                        .iter()
                        .position(|name| name.as_ref() == source_name)
                        .map(IndexPath::new);
                    cx.new(|cx| {
                        SelectState::new(SearchableVec::new(names), selected, w, cx)
                            .searchable(true)
                    })
                });
            let mut subscriptions =
                vec![cx.subscribe(&definition, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })];
            if let Some(source) = &source {
                subscriptions.push(cx.subscribe(
                    source,
                    |_, _, event: &SelectEvent<SearchableVec<SharedString>>, cx| {
                        if matches!(event, SelectEvent::Confirm(_)) {
                            cx.notify();
                        }
                    },
                ));
            }
            let script = cx.new(|cx| {
                EditorState::new(w, cx)
                    .language(if driver == DriverKind::Mongodb {
                        "json"
                    } else {
                        "sql"
                    })
                    .line_number(true)
            });
            let grid =
                cx.new(|cx| TableState::new(ResultGrid::default(), w, cx).cell_selectable(true));
            let key = c.browse.next_catalog_editor;
            c.browse.next_catalog_editor += 1;
            c.browse.catalog_editors.insert(
                key,
                CatalogEditor {
                    tab_order: self.database.tabs.allocate(),
                    table,
                    class,
                    driver,
                    definition,
                    source,
                    script,
                    grid,
                    options: ViewOptions::default(),
                    saved_value: (text, source_name, ViewOptions::default()),
                    panel: Panel::Definition,
                    busy: false,
                    message: String::new(),
                    error: false,
                    _subscriptions: subscriptions,
                },
            );
            key
        };
        c.browse.page = DatabasePage::CatalogEditor(key);
        self.database.active = Some(id.into());
        self.database.selected_group = None;
        self.database.focus(w, cx);
        cx.notify();
    }

    fn request_catalog_save(&mut self, key: usize, w: &mut Window, cx: &mut Context<Workbench>) {
        let Some(index) = self.database.index() else {
            return;
        };
        let c = &self.database.connections[index];
        let Some(editor) = c.browse.catalog_editors.get(&key) else {
            return;
        };
        if editor.busy {
            return;
        }
        let id = c.profile.id.clone();
        let generation = c.generation;
        if !editor.table.name.is_empty() {
            self.catalog_action(key, Some(editor.table.name.clone()), false, w, cx);
            return;
        }
        let function = editor.class == CatalogClass::Function;
        object_form(
            if function {
                "保存函数"
            } else {
                "保存视图"
            },
            None,
            vec![(
                "catalog-save-name",
                if function {
                    "函数名称"
                } else {
                    "视图名称"
                },
                String::new(),
            )],
            false,
            move |wb, values, _, w, cx| {
                wb.database_actions().submit_catalog_editor(
                    &id,
                    generation,
                    key,
                    Some(values[0].trim().to_owned()),
                    false,
                    w,
                    cx,
                )
            },
            w,
            cx,
        );
    }

    fn catalog_action(
        &mut self,
        key: usize,
        name: Option<String>,
        explain: bool,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let c = &self.database.connections[index];
        let id = c.profile.id.clone();
        if let Err(error) = self.submit_catalog_editor(&id, c.generation, key, name, explain, w, cx)
            && let Some(editor) = self.database.connections[index]
                .browse
                .catalog_editors
                .get_mut(&key)
        {
            editor.message = format!("{error:#}");
            editor.error = true;
            cx.notify();
        }
    }

    fn submit_catalog_editor(
        &mut self,
        id: &str,
        generation: u64,
        key: usize,
        name: Option<String>,
        explain: bool,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> anyhow::Result<()> {
        let index = self.database.connection_index(id).context("连接已移除")?;
        let c = &mut self.database.connections[index];
        let editor = c.browse.catalog_editors.get(&key).context("编辑器已关闭")?;
        anyhow::ensure!(
            c.generation == generation
                && c.main.connected
                && !editor.busy
                && !c.browse.changing_object(&editor.table),
            "请等待当前操作或重新打开编辑器"
        );
        let mut table = editor.table.clone();
        let replace = !table.name.is_empty();
        if let Some(name) = &name {
            table.name = name.clone();
        }
        let saving = name.is_some();
        let value = editor.value(cx);
        let (text, source) = (value.0.clone(), value.1.trim().to_owned());
        anyhow::ensure!(!text.trim().is_empty(), "请输入对象定义");
        let request = if editor.driver == DriverKind::Mongodb {
            let request = if editor.class == CatalogClass::Function {
                anyhow::ensure!(
                    saving
                        && !table.name.trim().is_empty()
                        && !table.name.chars().any(char::is_control),
                    "请输入有效函数名"
                );
                Operation::SaveFunction {
                    table: table.clone(),
                    code: text,
                    replace,
                }
            } else {
                devkit::database::catalog::mongo::collection_name(&source)
                    .context("请填写有效的源集合")?;
                devkit::database::catalog::mongo::view_pipeline(&text)?;
                if saving {
                    devkit::database::catalog::mongo::collection_name(&table.name)?;
                    Operation::SaveView {
                        table: table.clone(),
                        source,
                        pipeline: text,
                        replace,
                    }
                } else {
                    Operation::PreviewView {
                        table: table.clone(),
                        source,
                        pipeline: text,
                        explain,
                    }
                }
            };
            BrowseRequest::Mongo(request)
        } else {
            let view = editor.sql_view(text);
            if saving {
                view.create_sql(editor.driver, &table, replace)?;
                BrowseRequest::CreateSqlView {
                    table: table.clone(),
                    view,
                    replace,
                }
            } else {
                BrowseRequest::PreviewSqlView {
                    table: table.clone(),
                    view,
                    explain,
                }
            }
        };
        let response = c
            .browse
            .session
            .as_ref()
            .context("浏览会话已关闭")?
            .load(request)?;
        let editor = c.browse.catalog_editors.get_mut(&key).unwrap();
        editor.busy = true;
        editor.error = false;
        editor.message = if saving {
            "正在保存…"
        } else {
            "正在读取预览…"
        }
        .into();
        let id = id.to_owned();
        cx.spawn_in(w, async move |view, cx| {
            let result = response
                .await
                .context(if saving {
                    "未确认保存结果，请刷新目录核对"
                } else {
                    "预览会话已关闭"
                })
                .and_then(|r| r);
            let _ = view.update_in(cx, |wb, w, cx| {
                let Some(index) = wb.database.connection_index(&id) else {
                    return;
                };
                let c = &mut wb.database.connections[index];
                if c.generation != generation {
                    return;
                }
                let Some(editor) = c.browse.catalog_editors.get_mut(&key) else {
                    return;
                };
                editor.busy = false;
                match result {
                    Ok(BrowseReply::TableChanged) if saving => {
                        editor.table.name = table.name;
                        editor.saved_value = value;
                        editor.message = format!("{}已保存", editor.class.label());
                        let object = match (editor.driver, &table.schema) {
                            (DriverKind::Mongodb, _) if editor.class == CatalogClass::View => {
                                Object::Database(table.database)
                            }
                            (_, Some(schema)) => Object::PgFolder {
                                database: table.database,
                                schema: schema.clone(),
                                section: editor.class.section(),
                            },
                            _ => Object::Folder {
                                database: table.database,
                                section: editor.class.section(),
                            },
                        };
                        wb.database_actions()
                            .load_database_catalog(id, Some(object), w, cx);
                    }
                    Ok(BrowseReply::ViewPreview(data)) if !saving => {
                        editor.message = format!(
                            "{} · {} 行",
                            if explain {
                                "执行计划"
                            } else {
                                "预览结果"
                            },
                            data.rows.len()
                        );
                        editor.panel = Panel::Result;
                        editor.grid.update(cx, |grid, cx| {
                            grid.delegate_mut().data = data;
                            grid.refresh(cx);
                        });
                    }
                    other => {
                        editor.error = true;
                        editor.message = match other {
                            Err(e) => format!("{e:#}"),
                            _ => "数据库返回了不匹配的结果".into(),
                        };
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    pub(in crate::ui::database::browser) fn close_catalog_editor(
        &mut self,
        id: &str,
        key: usize,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(i) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[i];
        let Some(editor) = c.browse.catalog_editors.get(&key) else {
            return;
        };
        if editor.busy {
            return;
        }
        let id = c.profile.id.clone();
        let generation = c.generation;
        if !editor.dirty(cx) {
            self.remove_catalog_editor(&id, generation, key, cx);
            return;
        }
        let answer = dialogs::confirm(
            "关闭对象编辑器",
            "此定义有未保存的修改。",
            Some("继续编辑"),
            "不保存并关闭",
            w,
            cx,
        );
        cx.spawn_in(w, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update(cx, |wb, cx| {
                    wb.database_actions()
                        .remove_catalog_editor(&id, generation, key, cx)
                });
            }
        })
        .detach();
    }

    pub(in crate::ui::database::browser) fn remove_catalog_editor(
        &mut self,
        id: &str,
        generation: u64,
        key: usize,
        cx: &mut Context<Workbench>,
    ) {
        let Some(i) = self.database.connection_index(id) else {
            return;
        };
        let c = &mut self.database.connections[i];
        if c.generation != generation || c.browse.catalog_editors.get(&key).is_none_or(|e| e.busy) {
            return;
        }
        c.browse.catalog_editors.remove(&key);
        if c.browse.page == DatabasePage::CatalogEditor(key) {
            c.browse.page = DatabasePage::Objects;
        }
        cx.notify();
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui::database) fn catalog_editor_center(
        &self,
        key: usize,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let c = &self.database.connections[self.database.index().unwrap()];
        let editor = &c.browse.catalog_editors[&key];
        let p = Palette::new(self.dark);
        let function = editor.class == CatalogClass::Function;
        let mongo = editor.driver == DriverKind::Mongodb;
        let advanced = editor.class == CatalogClass::View
            && matches!(
                editor.driver,
                DriverKind::Mysql | DriverKind::Postgres | DriverKind::Dameng | DriverKind::Oracle
            );
        let bar = |id: &'static str, icon, label: &'static str| {
            Button::new(id)
                .small()
                .ghost()
                .icon(action_icon(icon, !editor.busy).size(px(14.)))
                .label(label)
        };
        div()
            .id(("module-workspace", Module::Database as usize))
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .key_context("DatabaseQuery")
            .on_action(cx.listener(move |wb, _: &SaveDatabaseQuery, w, cx| {
                wb.database_actions().request_catalog_save(key, w, cx)
            }))
            .child(self.database_pages(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .p_1()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        bar("catalog-editor-save", assets::IconName::Save, "保存")
                            .disabled(editor.busy)
                            .on_click(cx.listener(move |wb, _, w, cx| {
                                wb.database_actions().request_catalog_save(key, w, cx)
                            })),
                    )
                    .when(!function, |row| {
                        row.child(
                            bar("catalog-editor-preview", assets::IconName::Eye, "预览")
                                .disabled(editor.busy)
                                .on_click(cx.listener(move |wb, _, w, cx| {
                                    wb.database_actions()
                                        .catalog_action(key, None, false, w, cx)
                                })),
                        )
                        .child(
                            bar("catalog-editor-explain", assets::IconName::List, "解释")
                                .disabled(editor.busy)
                                .on_click(cx.listener(move |wb, _, w, cx| {
                                    wb.database_actions().catalog_action(key, None, true, w, cx)
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .px_2()
                            .text_size(ui_px(12.))
                            .text_color(p.muted)
                            .child(if let Some(schema) = &editor.table.schema {
                                format!("{} / {}.{schema}", c.profile.name, editor.table.database)
                            } else {
                                format!("{} / {}", c.profile.name, editor.table.database)
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .p_1()
                    .child(
                        Button::new("catalog-definition-tab")
                            .ghost()
                            .small()
                            .label(if mongo && !function {
                                "管道"
                            } else {
                                "定义"
                            })
                            .selected(editor.panel == Panel::Definition)
                            .on_click(cx.listener(move |wb, _, w, cx| {
                                wb.database_actions()
                                    .catalog_panel(key, Panel::Definition, w, cx)
                            })),
                    )
                    .when(advanced, |row| {
                        row.child(
                            Button::new("catalog-advanced-tab")
                                .ghost()
                                .small()
                                .label(tr("高级"))
                                .selected(editor.panel == Panel::Advanced)
                                .on_click(cx.listener(move |wb, _, w, cx| {
                                    wb.database_actions()
                                        .catalog_panel(key, Panel::Advanced, w, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("catalog-script-tab")
                            .ghost()
                            .small()
                            .label(if mongo { "脚本预览" } else { "SQL 预览" })
                            .selected(editor.panel == Panel::Script)
                            .on_click(cx.listener(move |wb, _, w, cx| {
                                wb.database_actions()
                                    .catalog_panel(key, Panel::Script, w, cx)
                            })),
                    ),
            )
            .when(editor.panel == Panel::Definition, |body| {
                body.when_some(editor.source.as_ref(), |body, source| {
                    body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_2()
                            .py_1()
                            .child(tr("源集合或视图"))
                            .child(
                                div()
                                    .id("catalog-view-source")
                                    .test_support()
                                    .w(px(250.))
                                    .child(
                                        Select::new(source)
                                            .placeholder(tr("选择源集合或视图"))
                                            .search_placeholder(tr("搜索源集合或视图"))
                                            .disabled(editor.busy),
                                    ),
                            ),
                    )
                })
                .child(
                    div()
                        .id("catalog-definition-editor")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(
                            Editor::new(&editor.definition)
                                .readonly(editor.busy)
                                .size_full(),
                        ),
                )
            })
            .when(editor.panel == Panel::Script, |body| {
                body.child(
                    div()
                        .id("catalog-script-editor")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(Editor::new(&editor.script).readonly(true).size_full()),
                )
            })
            .when(editor.panel == Panel::Advanced, |body| {
                body.child(self.catalog_view_options(key, editor, cx))
            })
            .when(editor.panel == Panel::Result, |body| {
                body.child(
                    div()
                        .id("catalog-preview-result")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(DataTable::new(&editor.grid)),
                )
            })
            .when(!editor.message.is_empty(), |body| {
                body.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(ui_px(12.))
                        .text_color(if editor.error {
                            rgb(0xe58b98).into()
                        } else {
                            p.muted
                        })
                        .child(editor.message.clone()),
                )
            })
            .into_any_element()
    }

    fn catalog_view_options(
        &self,
        key: usize,
        editor: &CatalogEditor,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement {
        let mut options = div().flex_1().flex().flex_col().gap_3().p_3();
        let row = |label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().w(px(105.)).child(label))
        };
        let button = |id, label, selected| {
            Button::new(id)
                .small()
                .ghost()
                .label(label)
                .selected(selected)
                .disabled(editor.busy)
        };
        let mut check = row("检查选项");
        let choices = if editor.driver == DriverKind::Oracle {
            &[
                ("view-check-none", "默认", None),
                ("view-check-cascaded", "启用", Some(ViewCheck::Cascaded)),
            ][..]
        } else {
            &[
                ("view-check-none", "默认", None),
                ("view-check-local", "本地", Some(ViewCheck::Local)),
                ("view-check-cascaded", "级联", Some(ViewCheck::Cascaded)),
            ][..]
        };
        for &(id, label, value) in choices {
            check = check.child(button(id, label, editor.options.check == value).on_click(
                cx.listener(move |wb, _, _, cx| {
                    wb.database_actions().change_view_options(
                        key,
                        |options| options.check = value,
                        cx,
                    );
                }),
            ));
        }
        options = options.child(check);
        if editor.driver == DriverKind::Mysql {
            let mut algorithms = row("算法");
            for (id, label, value) in [
                ("view-algorithm-none", "默认", None),
                ("view-algorithm-merge", "MERGE", Some(MysqlAlgorithm::Merge)),
                (
                    "view-algorithm-temp",
                    "TEMPTABLE",
                    Some(MysqlAlgorithm::TempTable),
                ),
            ] {
                algorithms = algorithms.child(
                    button(id, label, editor.options.algorithm == value).on_click(cx.listener(
                        move |wb, _, _, cx| {
                            wb.database_actions().change_view_options(
                                key,
                                |options| options.algorithm = value,
                                cx,
                            );
                        },
                    )),
                );
            }
            options
                .child(algorithms)
                .child(row("SQL 安全性").children([false, true].map(|invoker| {
                    let (id, label) = if invoker {
                        ("view-security-invoker", "调用者")
                    } else {
                        ("view-security-definer", "定义者")
                    };
                    button(id, label, editor.options.security_invoker == invoker).on_click(
                        cx.listener(move |wb, _, _, cx| {
                            wb.database_actions().change_view_options(
                                key,
                                |options| options.security_invoker = invoker,
                                cx,
                            );
                        }),
                    )
                })))
        } else if matches!(editor.driver, DriverKind::Oracle | DriverKind::Dameng) {
            options
        } else {
            options.child(row("安全屏障").children([false, true].map(|barrier| {
                let (id, label) = if barrier {
                    ("view-barrier-on", "启用")
                } else {
                    ("view-barrier-off", "默认")
                };
                button(id, label, editor.options.security_barrier == barrier).on_click(cx.listener(
                    move |wb, _, _, cx| {
                        wb.database_actions().change_view_options(
                            key,
                            |options| options.security_barrier = barrier,
                            cx,
                        );
                    },
                ))
            })))
        }
    }
}

impl DatabaseActions<'_> {
    fn change_view_options(
        &mut self,
        key: usize,
        update: impl FnOnce(&mut ViewOptions),
        cx: &mut Context<Workbench>,
    ) {
        if let Some(index) = self.database.index()
            && let Some(editor) = self.database.connections[index]
                .browse
                .catalog_editors
                .get_mut(&key)
            && !editor.busy
        {
            update(&mut editor.options);
            cx.notify();
        }
    }

    fn catalog_panel(
        &mut self,
        key: usize,
        panel: Panel,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let Some(editor) = self.database.connections[index]
            .browse
            .catalog_editors
            .get_mut(&key)
        else {
            return;
        };
        if panel == Panel::Script {
            let output = editor.script_text(cx).unwrap_or_else(|e| format!("{e:#}"));
            editor
                .script
                .update(cx, |state, cx| state.set_value(output, w, cx));
        }
        editor.panel = panel;
        editor.focus(w, cx);
        cx.notify();
    }
}
