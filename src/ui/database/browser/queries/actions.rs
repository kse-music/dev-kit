use crate::ui::database::browser::*;
use crate::ui::dialogs;
use gpui_kit::component::WindowExt;

pub(super) fn query_name(id: usize, draft: &SqlDraft) -> String {
    draft
        .name
        .clone()
        .unwrap_or_else(|| format!("查询 {}", id + 1))
}

pub(in crate::ui::database::browser) fn query_object(id: usize, draft: &SqlDraft) -> Object {
    Object::Query {
        database: draft.database.clone(),
        index: id,
        name: query_name(id, draft),
    }
}

pub(in crate::ui::database::browser) fn query_parent(draft: &SqlDraft) -> Object {
    match &draft.schema {
        Some(schema) => Object::PgFolder {
            database: draft.database.clone(),
            schema: schema.clone(),
            section: Section::Queries,
        },
        None => Object::Folder {
            database: draft.database.clone(),
            section: Section::Queries,
        },
    }
}

impl DatabaseConnection {
    pub(in crate::ui::database::browser) fn insert_query(&mut self, draft: SqlDraft) -> usize {
        while self.drafts.iter().any(|(&id, other)| {
            other.database == draft.database
                && other.schema == draft.schema
                && query_name(id, other) == query_name(self.next_query, &draft)
        }) {
            self.next_query += 1;
        }
        let id = self.next_query;
        self.next_query += 1;
        self.drafts.insert(id, draft);
        id
    }

    fn query_can_delete(&self, id: usize) -> bool {
        self.saved_queries.contains_key(&id)
            && self.query_tabs.get(&id).is_none_or(|tab| !tab.working())
    }

    pub(in crate::ui::database) fn query_is_dirty(&self, query: usize, cx: &App) -> bool {
        let Some(pane) = self.query_tabs.get(&query) else {
            return false;
        };
        let text = pane.editor.read(cx).value();
        let draft = &self.drafts[&query];
        self.saved_queries
            .get(&query)
            .map_or(!text.is_empty(), |saved| {
                saved.command != text.as_ref()
                    || saved.database != draft.database
                    || saved.schema != draft.schema
            })
    }

    fn sync_saved_query_node(&mut self, query: usize, previous: Option<&SqlDraft>) {
        let old = previous.map(|draft| query_object(query, draft));
        let previous_parent = previous.map(query_parent);
        let draft = &self.saved_queries[&query];
        let node = Node::query(query, draft);
        let parent = query_parent(draft);
        let object = node.object.clone();
        if let Some(previous_parent) = &previous_parent
            && let Some(folder) = Node::find_mut(&mut self.browse.nodes, previous_parent)
        {
            folder.children.retain(|n| Some(&n.object) != old.as_ref());
        }
        if let Some(folder) = Node::find_mut(&mut self.browse.nodes, &parent) {
            folder.children.push(node);
            folder.children.sort_by_key(|node| match node.object {
                Object::Query { index, .. } => index,
                _ => usize::MAX,
            });
            folder.expanded = true;
        }
        let same_parent = previous_parent.as_ref() == Some(&parent);
        if old.is_some() && self.browse.selected == old {
            self.browse.selected = if same_parent {
                Some(object.clone())
            } else {
                previous_parent
            };
        }
        if old.is_some() && self.browse.list_selection == old {
            self.browse.list_selection = same_parent.then_some(object);
        }
    }

    pub(in crate::ui::database::browser) fn query_item_menu(
        &self,
        view: &WeakEntity<Workbench>,
        mut menu: PopupMenu,
        query: usize,
    ) -> PopupMenu {
        let Some(draft) = self.drafts.get(&query) else {
            return menu;
        };
        let connection = self.profile.id.clone();
        if !self.saved_queries.contains_key(&query) {
            return menu.item(tree_menu_item(
                view,
                "保存查询…",
                assets::IconName::Save,
                move |wb, w, cx| {
                    wb.save_query(&connection, query, false, w, cx);
                },
            ));
        }
        let open = connection.clone();
        menu = menu
            .item(tree_menu_item(
                view,
                "设计查询",
                assets::IconName::SquarePen,
                move |wb, w, cx| {
                    if let Some(index) = wb.database.connection_index(&open) {
                        wb.open_sql_query(index, query, w, cx);
                    }
                },
            ))
            .item(self.query_new_item(view, query_parent(draft)))
            .separator();
        for (label, icon, action) in [
            (
                "复制查询",
                assets::IconName::Copy,
                Workbench::copy_query as QueryAction,
            ),
            (
                "重命名",
                assets::IconName::SquarePen,
                Workbench::rename_query,
            ),
            (
                "删除查询",
                assets::IconName::Trash,
                Workbench::confirm_delete_query,
            ),
            (
                "导出查询…",
                assets::IconName::Download,
                Workbench::export_query,
            ),
        ] {
            let id = connection.clone();
            menu = menu.item(
                tree_menu_item(view, label, icon, move |wb, w, cx| {
                    action(wb, &id, query, w, cx)
                })
                .disabled(label == "删除查询" && !self.query_can_delete(query)),
            );
        }
        menu
    }

    fn query_new_item(&self, view: &WeakEntity<Workbench>, parent: Object) -> PopupMenuItem {
        let id = self.profile.id.clone();
        tree_menu_item(
            view,
            "新建查询",
            assets::IconName::FilePlus,
            move |wb, w, cx| {
                let (database, schema) = query_scope(&parent);
                wb.new_database_query(&id, database, schema, w, cx);
            },
        )
    }
}

type QueryAction = fn(&mut Workbench, &str, usize, &mut Window, &mut Context<Workbench>);

fn query_scope(parent: &Object) -> (&str, Option<&str>) {
    match parent {
        Object::Folder { database, .. } => (database, None),
        Object::PgFolder {
            database, schema, ..
        } => (database, Some(schema)),
        _ => unreachable!("query scope requires a folder"),
    }
}

impl Workbench {
    pub(in crate::ui::database::browser) fn query_list_toolbar(
        &self,
        connection: &DatabaseConnection,
        parent: Object,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = match connection.browse.list_selection {
            Some(Object::Query { index, .. }) => Some(index),
            _ => None,
        };
        let id = connection.profile.id.clone();
        let edit = id.clone();
        let delete = id.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .child(
                Button::new("object-open-query")
                    .label(tr("设计查询"))
                    .icon(Icon::new(assets::IconName::SquarePen).size(px(14.)))
                    .small()
                    .ghost()
                    .disabled(selected.is_none())
                    .on_click(cx.listener(move |wb, _, w, cx| {
                        if let (Some(index), Some(query)) =
                            (wb.database.connection_index(&edit), selected)
                        {
                            wb.open_sql_query(index, query, w, cx);
                        }
                    })),
            )
            .child(
                Button::new("object-new-query")
                    .label(tr("新建查询"))
                    .icon(Icon::new(assets::IconName::CirclePlus).size(px(14.)))
                    .small()
                    .ghost()
                    .on_click(cx.listener(move |wb, _, w, cx| {
                        let (database, schema) = query_scope(&parent);
                        wb.new_database_query(&id, database, schema, w, cx);
                    })),
            )
            .child(
                Button::new("object-delete-query")
                    .label(tr("删除查询"))
                    .icon(Icon::new(assets::IconName::Trash).size(px(14.)))
                    .small()
                    .ghost()
                    .disabled(selected.is_none_or(|query| !connection.query_can_delete(query)))
                    .on_click(cx.listener(move |wb, _, w, cx| {
                        if let Some(query) = selected {
                            wb.confirm_delete_query(&delete, query, w, cx);
                        }
                    })),
            )
            .into_any_element()
    }

    pub(in crate::ui::database::browser) fn query_object_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        object: &Object,
        tree: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let id = connection.profile.id.clone();
        let selected = object.clone();
        let object = object.clone();
        let selection_id = id.clone();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                let Some(index) = (if tree {
                    this.database.select_connection(&selection_id)
                } else {
                    this.database.connection_index(&selection_id)
                }) else {
                    return;
                };
                if tree {
                    this.database.tree_focus.focus(window, cx);
                    this.database.connections[index].browse.selected = Some(selected.clone());
                } else {
                    this.database.objects_focus.focus(window, cx);
                }
                this.database.connections[index].browse.list_selection =
                    matches!(selected, Object::Query { .. }).then(|| selected.clone());
                cx.notify();
            }),
        )
        .context_menu(move |menu, _, cx| {
            let Some(entity) = view.upgrade() else {
                return menu;
            };
            let wb = entity.read(cx);
            let Some(index) = wb.database.connection_index(&id) else {
                return menu;
            };
            let connection = &wb.database.connections[index];
            if let Object::Query { index, .. } = object {
                return connection.query_item_menu(&view, menu, index);
            }
            let menu = menu.item(connection.query_new_item(&view, object.clone()));
            let menu = if object == Object::connection_queries()
                && matches!(
                    connection.profile.config.kind(),
                    DriverKind::Mongodb | DriverKind::Redis
                )
                && !connection.profile.command.trim().is_empty()
            {
                let id = id.clone();
                menu.item(tree_menu_item(
                    &view,
                    "恢复旧命令草稿",
                    assets::IconName::FileCode,
                    move |wb, w, cx| {
                        let Some(index) = wb.database.connection_index(&id) else {
                            return;
                        };
                        let profile = &wb.database.connections[index].profile;
                        let database = profile.config.database();
                        let command = profile.command.clone();
                        wb.new_database_query_with_text(&id, &database, None, command, w, cx);
                    },
                ))
            } else {
                menu
            };
            let refresh_id = id.clone();
            let folder = object.clone();
            let id = id.clone();
            let parent = object.clone();
            menu.item(tree_menu_item(
                &view,
                "打开外部查询…",
                assets::IconName::FolderOpen,
                move |wb, w, cx| wb.import_query(&id, parent.clone(), w, cx),
            ))
            .item(tree_menu_item(
                &view,
                "刷新",
                assets::IconName::RefreshCw,
                move |wb, _, cx| {
                    let Some(index) = wb.database.connection_index(&refresh_id) else {
                        return;
                    };
                    let c = &mut wb.database.connections[index];
                    if let Some(node) = Node::find_mut(&mut c.browse.nodes, &folder) {
                        node.children = c
                            .saved_queries
                            .iter()
                            .filter(|(_, draft)| query_parent(draft) == folder)
                            .map(|(&i, draft)| Node::query(i, draft))
                            .collect();
                        cx.notify();
                    }
                },
            ))
        })
        .into_any_element()
    }

    pub(in crate::ui::database::browser) fn query_shortcut(
        &mut self,
        surface: TableSurface,
        delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !surface.focus(&self.database).is_focused(window) {
            return false;
        }
        let Some(index) = self.database.index() else {
            return false;
        };
        let connection = &self.database.connections[index];
        let selected = match surface {
            TableSurface::Tree => &connection.browse.selected,
            TableSurface::List => &connection.browse.list_selection,
        };
        let Some(Object::Query { index: query, .. }) = selected else {
            return false;
        };
        let (id, query) = (connection.profile.id.clone(), *query);
        if delete {
            self.confirm_delete_query(&id, query, window, cx);
        } else {
            self.rename_query(&id, query, window, cx);
        }
        true
    }

    fn confirm_delete_query(
        &mut self,
        id: &str,
        query: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &self.database.connections[index];
        if !connection.query_can_delete(query) {
            return;
        }
        let name = query_name(query, &connection.saved_queries[&query]);
        let answer = dialogs::confirm(
            "删除查询",
            format!(
                "删除连接「{}」的本地查询「{name}」？",
                connection.profile.name
            ),
            Some("取消"),
            "删除查询",
            w,
            cx,
        );
        let id = id.to_owned();
        cx.spawn_in(w, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |wb, _, cx| wb.delete_query(&id, query, cx));
            }
        })
        .detach();
    }

    fn delete_query(&mut self, id: &str, query: usize, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        if !self.database.connections[index].query_can_delete(query) {
            return;
        }
        let mut saved = self.database.snapshot();
        saved
            .queries
            .get_mut(id)
            .unwrap()
            .retain(|draft| draft.id != Some(query));
        if saved.queries[id].is_empty() {
            saved.queries.remove(id);
        }
        if let Err(error) = self.save_workspace(saved) {
            self.query_error("删除查询失败", error, cx);
            return;
        }
        let c = &mut self.database.connections[index];
        c.drafts.remove(&query);
        let draft = c.saved_queries.remove(&query).unwrap();
        let object = query_object(query, &draft);
        let parent = query_parent(&draft);
        if let Some(folder) = Node::find_mut(&mut c.browse.nodes, &parent) {
            folder.children.retain(|node| node.object != object);
        }
        if c.browse.selected.as_ref() == Some(&object) {
            c.browse.selected = Node::find(&c.browse.nodes, &parent).map(|_| parent);
        }
        if c.browse.list_selection.as_ref() == Some(&object) {
            c.browse.list_selection = None;
        }
        c.query_tabs.remove(&query);
        if c.browse.page == DatabasePage::Query(Some(query)) {
            c.browse.page = DatabasePage::Objects;
        }
        self.status = format!("已删除查询「{}」", object.name());
        self.status_error = false;
        cx.notify();
    }

    fn rename_query(&mut self, id: &str, query: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.query_name_dialog(id, query, true, false, w, cx);
    }

    pub(in crate::ui::database) fn save_active_query(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &self.database.connections[index];
        let DatabasePage::Query(Some(query)) = connection.browse.page else {
            return;
        };
        let id = connection.profile.id.clone();
        self.save_query(&id, query, false, w, cx);
    }

    pub(in crate::ui::database::browser) fn save_query(
        &mut self,
        id: &str,
        query: usize,
        close: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[index];
        let Some(pane) = c.query_tabs.get(&query) else {
            return;
        };
        if pane.working() {
            return;
        }
        let Some(saved) = c.saved_queries.get(&query) else {
            self.query_name_dialog(id, query, false, close, w, cx);
            return;
        };
        let name = query_name(query, saved);
        if let Err(e) = self.write_query(id, query, name, false, cx) {
            self.query_error("保存查询失败", e, cx);
        } else if close {
            self.finish_close_query(id, query, cx);
        }
    }

    fn query_name_dialog(
        &mut self,
        id: &str,
        query: usize,
        rename: bool,
        close: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[index];
        let Some(draft) = (if rename {
            c.saved_queries.get(&query)
        } else {
            c.drafts.get(&query)
        }) else {
            return;
        };
        let name = if rename {
            query_name(query, draft)
        } else {
            String::new()
        };
        let location = [
            Some(c.profile.name.as_str()),
            (!draft.database.is_empty()).then_some(draft.database.as_str()),
            draft.schema.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" / ");
        let input = cx.new(|cx| InputState::new(w, cx).default_value(name));
        let message = Rc::new(std::cell::RefCell::new(String::new()));
        let view = cx.entity().downgrade();
        let id = id.to_owned();
        let focus = std::cell::Cell::new(true);
        w.open_alert_dialog(cx, move |dialog, w, cx| {
            if focus.replace(false) {
                input.read(cx).focus_handle(cx).focus(w, cx);
                input.update(cx, |state, cx| state.select_all(w, cx));
            }
            let error = message.clone();
            let view = view.clone();
            let return_focus = view.clone();
            let input = input.clone();
            let id = id.clone();
            dialog
                .title(if rename {
                    "重命名查询"
                } else {
                    "保存查询"
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .id("query-name")
                        .test_support()
                        .child(tr("查询名称"))
                        .child(Input::new(&input)),
                )
                .when(!rename, |dialog| {
                    dialog.child(format!("保存位置　{location}"))
                })
                .when(!message.borrow().is_empty(), |dialog| {
                    dialog.child(message.borrow().clone())
                })
                .show_cancel(true)
                .cancel_text("取消")
                .ok_text("保存")
                .on_close(move |_, w, cx| {
                    if rename || close {
                        return;
                    }
                    let view = return_focus.clone();
                    w.defer(cx, move |w, cx| {
                        let Some(entity) = view.upgrade() else { return };
                        let wb = entity.read(cx);
                        let Some(index) = wb.database.index() else {
                            return;
                        };
                        let c = &wb.database.connections[index];
                        if c.browse.page == DatabasePage::Query(Some(query))
                            && let Some(pane) = c.query_tabs.get(&query)
                        {
                            pane.editor.read(cx).focus_handle(cx).focus(w, cx);
                        }
                    });
                })
                .on_ok(move |_, w, cx| {
                    let name = input.read(cx).value().trim().to_owned();
                    let result = view.update(cx, |wb, cx| {
                        wb.write_query(&id, query, name, rename, cx)?;
                        if close {
                            wb.finish_close_query(&id, query, cx);
                        }
                        Ok::<_, anyhow::Error>(())
                    });
                    match result {
                        Ok(Ok(())) | Err(_) => true,
                        Ok(Err(e)) => {
                            *error.borrow_mut() = format!("{e:#}");
                            w.refresh();
                            false
                        }
                    }
                })
        });
    }

    fn write_query(
        &mut self,
        id: &str,
        query: usize,
        name: String,
        rename: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !name.is_empty() && !name.chars().any(char::is_control),
            "请输入有效的查询名称"
        );
        let index = self.database.connection_index(id).context("连接已移除")?;
        let c = &self.database.connections[index];
        let mut record = if rename {
            c.saved_queries.get(&query).context("查询已删除")?.clone()
        } else {
            let mut draft = c.drafts.get(&query).context("查询已关闭")?.clone();
            let pane = c.query_tabs.get(&query).context("查询已关闭")?;
            anyhow::ensure!(!pane.working(), "请等待查询完成");
            draft.command = pane.editor.read(cx).value().to_string();
            draft.modified_at = Some(chrono::Utc::now());
            draft
        };
        let parent = query_parent(&record);
        anyhow::ensure!(
            !c.saved_queries.iter().any(|(&i, other)| i != query
                && query_parent(other) == parent
                && query_name(i, other) == name),
            "此目录已有同名查询"
        );
        record.id = Some(query);
        record.name = Some(name.clone());
        let mut saved = self.database.snapshot();
        let records = saved.queries.entry(id.to_owned()).or_default();
        if let Some(existing) = records.iter_mut().find(|d| d.id == Some(query)) {
            *existing = record.clone();
        } else {
            records.push(record.clone());
        }
        self.save_workspace(saved).context("无法保存查询")?;
        let c = &mut self.database.connections[index];
        if rename {
            c.drafts.get_mut(&query).unwrap().name = Some(name);
        } else {
            c.drafts.insert(query, record.clone());
        }
        let previous = c.saved_queries.insert(query, record);
        c.sync_saved_query_node(query, previous.as_ref());
        self.status = if rename {
            "已重命名查询"
        } else {
            "已保存查询"
        }
        .into();
        self.status_error = false;
        cx.notify();
        Ok(())
    }

    fn copy_query(&mut self, id: &str, query: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[index];
        let Some(draft) = c.drafts.get(&query) else {
            return;
        };
        let (database, schema) = (draft.database.clone(), draft.schema.clone());
        let command = c.query_tabs.get(&query).map_or_else(
            || draft.command.clone(),
            |pane| pane.editor.read(cx).value().to_string(),
        );
        self.new_database_query_with_text(id, &database, schema.as_deref(), command, w, cx);
    }

    fn import_query(&mut self, id: &str, parent: Object, w: &mut Window, cx: &mut Context<Self>) {
        let prompt = dialogs::open_file("打开外部查询", cx);
        let id = id.to_owned();
        cx.spawn_in(w, async move |view, cx| {
            let result = async {
                let Some(path) = prompt.await? else {
                    return Ok(None);
                };
                let text = cx
                    .background_spawn(async move { std::fs::read_to_string(path) })
                    .await?;
                Ok::<_, anyhow::Error>(Some(text))
            }
            .await;
            let _ = view.update_in(cx, |wb, w, cx| match result {
                Ok(Some(text)) => {
                    let (database, schema) = query_scope(&parent);
                    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                    wb.new_database_query_with_text(&id, database, schema, text.to_owned(), w, cx);
                }
                Err(error) => wb.query_error("打开查询文件失败", error, cx),
                Ok(None) => {}
            });
        })
        .detach();
    }

    fn export_query(&mut self, id: &str, query: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[index];
        let Some(draft) = c.drafts.get(&query) else {
            return;
        };
        let text = c.query_tabs.get(&query).map_or_else(
            || draft.command.clone(),
            |tab| tab.editor.read(cx).value().to_string(),
        );
        let name =
            query_name(query, draft).replace(['/', '\\', ':', '?', '*', '"', '<', '>', '|'], "_");
        let extension = if c.profile.config.kind().language() == "sql" {
            "sql"
        } else {
            "txt"
        };
        let prompt = dialogs::save_file(&format!("{name}.{extension}"), cx);
        cx.spawn_in(w, async move |view, cx| {
            let result = async {
                let Some(path) = prompt.await? else {
                    return Ok(false);
                };
                cx.background_spawn(async move {
                    use std::io::Write;
                    let parent = path.parent().context("查询文件缺少保存目录")?;
                    let mut file = tempfile::NamedTempFile::new_in(parent)?;
                    file.write_all(text.as_bytes())?;
                    file.persist(path)?;
                    Ok::<_, anyhow::Error>(true)
                })
                .await
            }
            .await;
            let _ = view.update_in(cx, |wb, _, cx| match result {
                Ok(true) => {
                    wb.status = "已导出查询".into();
                    wb.status_error = false;
                    cx.notify();
                }
                Err(error) => wb.query_error("导出查询失败", error, cx),
                Ok(false) => {}
            });
        })
        .detach();
    }

    fn query_error(&mut self, label: &str, error: anyhow::Error, cx: &mut Context<Self>) {
        self.status = format!("{label} · {error:#}");
        self.status_error = true;
        cx.notify();
    }
}
