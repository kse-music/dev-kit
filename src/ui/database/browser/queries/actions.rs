use crate::ui::database::browser::*;
use crate::ui::dialogs;
use gpui_kit::component::WindowExt;

pub(in crate::ui::database::browser) fn query_object(id: usize, draft: &SqlDraft) -> Object {
    Object::Query {
        database: draft.database.clone(),
        index: id,
        name: draft.display_name(),
    }
}

fn query_parent(draft: &SqlDraft) -> Object {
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

fn query_list_parent(kind: DriverKind, draft: &SqlDraft) -> Object {
    if kind == DriverKind::Postgres && draft.schema.is_none() {
        Object::connection_queries()
    } else {
        query_parent(draft)
    }
}

impl DatabaseConnection {
    fn offers_new_query(&self, schema: Option<&str>) -> bool {
        !matches!(
            self.profile.config.kind(),
            DriverKind::Postgres | DriverKind::SqlServer | DriverKind::Oracle
        ) || schema.is_some()
    }

    pub(in crate::ui::database::browser) fn saved_query_nodes(&self, parent: &Object) -> Vec<Node> {
        let kind = self.profile.config.kind();
        self.queries
            .saved
            .iter()
            .filter(|(_, draft)| query_list_parent(kind, draft) == *parent)
            .map(|(&index, draft)| Node::query(index, draft))
            .collect()
    }

    fn query_can_delete(&self, id: usize) -> bool {
        self.queries.saved.contains_key(&id)
            && self.query_tabs.get(&id).is_none_or(|tab| !tab.working())
    }

    pub(in crate::ui::database) fn query_is_dirty(&self, query: usize, cx: &App) -> bool {
        let Some(pane) = self.query_tabs.get(&query) else {
            return false;
        };
        self.queries
            .is_dirty(query, pane.editor.read(cx).value().as_ref())
    }

    fn prepare_query_save(
        &self,
        query: usize,
        name: String,
        mode: QuerySaveMode,
        cx: &App,
    ) -> anyhow::Result<QuerySave> {
        let record = match mode {
            QuerySaveMode::Rename => self.queries.rename(query, name)?,
            QuerySaveMode::Save | QuerySaveMode::SaveAndClose => {
                let pane = self.query_tabs.get(&query).context("查询已关闭")?;
                anyhow::ensure!(!pane.working(), "请等待查询完成");
                self.queries
                    .capture(query, name, pane.editor.read(cx).value().to_string())?
            }
        };
        Ok(QuerySave {
            connection: self.profile.id.clone(),
            record,
            mode,
        })
    }

    fn sync_saved_query_node(&mut self, query: usize, previous: Option<&SqlDraft>) {
        let kind = self.profile.config.kind();
        let old = previous.map(|draft| query_object(query, draft));
        let previous_parent = previous.map(|draft| query_list_parent(kind, draft));
        let draft = &self.queries.saved[&query];
        let node = Node::query(query, draft);
        let parent = query_list_parent(kind, draft);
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
        }
        let same_parent = previous_parent.as_ref() == Some(&parent);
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
        let Some(draft) = self.queries.current.get(&query) else {
            return menu;
        };
        let connection = self.profile.id.clone();
        if !self.queries.saved.contains_key(&query) {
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
                        wb.database_actions().open_sql_query(index, query, w, cx);
                    }
                },
            ))
            .when(self.offers_new_query(draft.schema.as_deref()), |menu| {
                menu.item(self.query_new_item(view, query_parent(draft)))
            })
            .separator();
        let items: [(_, _, QueryAction); 4] = [
            (
                "复制查询",
                assets::IconName::Copy,
                |db, id, query, window, cx| db.copy_query(id, query, window, cx),
            ),
            (
                "重命名",
                assets::IconName::SquarePen,
                |db, id, query, window, cx| db.rename_query(id, query, window, cx),
            ),
            (
                "删除查询",
                assets::IconName::Trash,
                |db, id, query, window, cx| db.confirm_delete_query(id, query, window, cx),
            ),
            (
                "导出查询…",
                assets::IconName::Download,
                |db, id, query, window, cx| db.export_query(id, query, window, cx),
            ),
        ];
        for (label, icon, action) in items {
            let id = connection.clone();
            menu = menu.item(
                tree_menu_item(view, label, icon, move |wb, w, cx| {
                    action(&mut wb.database_actions(), &id, query, w, cx)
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
                wb.database_actions()
                    .new_database_query(&id, database, schema, w, cx);
            },
        )
    }
}

type QueryAction = fn(&mut DatabaseActions<'_>, &str, usize, &mut Window, &mut Context<Workbench>);

fn query_scope(parent: &Object) -> (&str, Option<&str>) {
    match parent {
        Object::Folder { database, .. } => (database, None),
        Object::PgFolder {
            database, schema, ..
        } => (database, Some(schema)),
        _ => unreachable!("query scope requires a folder"),
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui::database::browser) fn query_list_toolbar(
        &self,
        connection: &DatabaseConnection,
        parent: Object,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let selected = match connection.object_list_selection(cx) {
            Some(Object::Query { index, .. }) => Some(*index),
            _ => None,
        };
        let id = connection.profile.id.clone();
        let edit = id.clone();
        let delete = id.clone();
        let show_new_query = connection.offers_new_query(query_scope(&parent).1);
        let can_delete = selected.is_some_and(|query| connection.query_can_delete(query));
        div()
            .flex()
            .items_center()
            .gap_1()
            .flex_wrap()
            .child(
                Button::new("object-open-query")
                    .label(tr("设计查询"))
                    .icon(
                        action_icon(assets::IconName::SquarePen, selected.is_some()).size(px(14.)),
                    )
                    .small()
                    .ghost()
                    .disabled(selected.is_none())
                    .on_click(cx.listener(move |wb, _, w, cx| {
                        if let (Some(index), Some(query)) =
                            (wb.database.connection_index(&edit), selected)
                        {
                            wb.database_actions().open_sql_query(index, query, w, cx);
                        }
                    })),
            )
            .when(show_new_query, |toolbar| {
                toolbar.child(
                    Button::new("object-new-query")
                        .label(tr("新建查询"))
                        .icon(action_icon(assets::IconName::CirclePlus, true).size(px(14.)))
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |wb, _, w, cx| {
                            let (database, schema) = query_scope(&parent);
                            wb.database_actions()
                                .new_database_query(&id, database, schema, w, cx);
                        })),
                )
            })
            .child(
                Button::new("object-delete-query")
                    .label(tr("删除查询"))
                    .icon(action_icon(assets::IconName::Trash, can_delete).size(px(14.)))
                    .small()
                    .ghost()
                    .disabled(!can_delete)
                    .on_click(cx.listener(move |wb, _, w, cx| {
                        if let Some(query) = selected {
                            wb.database_actions()
                                .confirm_delete_query(&delete, query, w, cx);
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
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let id = connection.profile.id.clone();
        let selected = object.clone();
        let object = object.clone();
        let selection_id = id.clone();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                if tree {
                    this.database.sidebar.tree_focus.focus(window, cx);
                    this.database_actions().select_database_object(
                        selection_id.clone(),
                        selected.clone(),
                        false,
                        window,
                        cx,
                    );
                } else if let Some(index) = this.database.connection_index(&selection_id) {
                    this.database.objects_focus.focus(window, cx);
                    this.database.connections[index].browse.list_selection =
                        matches!(selected, Object::Query { .. }).then(|| selected.clone());
                    cx.notify();
                }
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
            let menu = menu.when(
                connection.offers_new_query(query_scope(&object).1),
                |menu| menu.item(connection.query_new_item(&view, object.clone())),
            );
            let connection_list = !tree
                && object == Object::connection_queries()
                && connection.browse.selected.is_none();
            let refresh = connection
                .catalog_list_refresh_item(&view, (!connection_list).then(|| object.clone()));
            let id = id.clone();
            let parent = object.clone();
            menu.item(tree_menu_item(
                &view,
                "打开外部查询…",
                assets::IconName::FolderOpen,
                move |wb, w, cx| {
                    wb.database_actions()
                        .import_query(&id, parent.clone(), w, cx)
                },
            ))
            .item(refresh)
        })
        .into_any_element()
    }
}

impl DatabaseActions<'_> {
    pub(in crate::ui::database::browser) fn query_shortcut(
        &mut self,
        delete: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> bool {
        if !self.database.objects_focus.is_focused(window) {
            return false;
        }
        let Some(index) = self.database.index() else {
            return false;
        };
        let connection = &self.database.connections[index];
        let Some(Object::Query { index: query, .. }) = connection.object_list_selection(cx) else {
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
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &self.database.connections[index];
        if !connection.query_can_delete(query) {
            return;
        }
        let name = connection.queries.saved[&query].display_name();
        let answer = dialogs::confirm(
            "删除查询",
            format!("确定要删除本地查询「{name}」吗？"),
            Some("取消"),
            "删除查询",
            w,
            cx,
        );
        let id = id.to_owned();
        cx.spawn_in(w, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |wb, w, cx| wb.delete_query(&id, query, w, cx));
            }
        })
        .detach();
    }
}

impl Workbench {
    fn delete_query(&mut self, id: &str, query: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        if !self.database.connections[index].query_can_delete(query) {
            return;
        }
        let mut snapshot = self.workspace_snapshot();
        if let Err(error) = snapshot.database.remove_query(id, query) {
            self.query_error("删除查询失败", error, cx);
            return;
        }
        let id = id.to_owned();
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            w,
            cx,
            move |this, result, _, cx| {
                if let Err(error) = result {
                    this.query_error("删除查询失败", error, cx);
                    return;
                }
                this.remove_saved_query(&id, query, cx);
            },
        );
    }

    fn remove_saved_query(&mut self, id: &str, query: usize, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &mut self.database.connections[index];
        c.queries.current.remove(&query);
        let draft = c.queries.saved.remove(&query).unwrap();
        let object = query_object(query, &draft);
        let parent = query_list_parent(c.profile.config.kind(), &draft);
        if let Some(folder) = Node::find_mut(&mut c.browse.nodes, &parent) {
            folder.children.retain(|node| node.object != object);
        }
        if c.browse.list_selection.as_ref() == Some(&object) {
            c.browse.list_selection = None;
        }
        c.query_tabs.remove(&query);
        if c.browse.page == DatabasePage::Query(Some(query)) {
            c.browse.page = DatabasePage::Objects;
        }
        self.status.message = format!("已删除查询「{}」", object.name());
        self.status.error = false;
        cx.notify();
    }
}

impl DatabaseActions<'_> {
    fn rename_query(
        &mut self,
        id: &str,
        query: usize,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        self.query_name_dialog(id, query, QuerySaveMode::Rename, w, cx);
    }
}

impl Workbench {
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
        let mode = if close {
            QuerySaveMode::SaveAndClose
        } else {
            QuerySaveMode::Save
        };
        let Some(saved) = c.queries.saved.get(&query) else {
            self.database_actions()
                .query_name_dialog(id, query, mode, w, cx);
            return;
        };
        let name = saved.display_name();
        let result = c
            .prepare_query_save(query, name, mode, cx)
            .and_then(|save| self.write_query(save, None, w, cx));
        if let Err(e) = result {
            self.query_error("保存查询失败", e, cx);
        }
    }
}

impl DatabaseActions<'_> {
    fn query_name_dialog(
        &mut self,
        id: &str,
        query: usize,
        mode: QuerySaveMode,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[index];
        let rename = mode == QuerySaveMode::Rename;
        let Some(draft) = (if rename {
            c.queries.saved.get(&query)
        } else {
            c.queries.current.get(&query)
        }) else {
            return;
        };
        let name = if rename {
            draft.display_name()
        } else {
            String::new()
        };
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
            let saving = view
                .upgrade()
                .is_some_and(|view| view.read(cx).saves.write.is_some());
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
                        .child(Input::new(&input).disabled(saving)),
                )
                .when(!message.borrow().is_empty(), |dialog| {
                    dialog.child(message.borrow().clone())
                })
                .show_cancel(true)
                .cancel_text("取消")
                .ok_text(if saving {
                    tr("正在保存工作区…")
                } else {
                    tr("保存")
                })
                .on_cancel(move |_, _, _| !saving)
                .on_close(move |_, w, cx| {
                    if mode != QuerySaveMode::Save {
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
                    if saving {
                        return false;
                    }
                    let name = input.read(cx).value().trim().to_owned();
                    let result = view.update(cx, |wb, cx| {
                        let index = wb.database.connection_index(&id).context("连接已移除")?;
                        let save = wb.database.connections[index]
                            .prepare_query_save(query, name, mode, cx)?;
                        wb.write_query(save, Some(error.clone()), w, cx)
                    });
                    match result {
                        Err(_) => true,
                        Ok(Ok(())) => {
                            w.refresh();
                            false
                        }
                        Ok(Err(e)) => {
                            *error.borrow_mut() = format!("{e:#}");
                            w.refresh();
                            false
                        }
                    }
                })
        });
    }
}

impl Workbench {
    fn write_query(
        &mut self,
        save: QuerySave,
        dialog: Option<Rc<std::cell::RefCell<String>>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let mut snapshot = self.workspace_snapshot();
        snapshot
            .database
            .save_query(&save.connection, save.record.clone())?;
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Query,
            w,
            cx,
            move |this, result, w, cx| {
                if let Err(error) = result {
                    if let Some(message) = dialog {
                        *message.borrow_mut() = format!("{error:#}");
                        w.refresh();
                    } else {
                        this.query_error("保存查询失败", error, cx);
                    }
                    return;
                }
                if dialog.is_some() {
                    w.close_dialog(cx);
                }
                if let Some(status) = this.database_actions().query_saved(save, cx) {
                    this.status.message = status.into();
                    this.status.error = false;
                }
            },
        );
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuerySaveMode {
    Save,
    SaveAndClose,
    Rename,
}

struct QuerySave {
    connection: String,
    record: SqlDraft,
    mode: QuerySaveMode,
}

impl DatabaseActions<'_> {
    fn query_saved(
        &mut self,
        save: QuerySave,
        cx: &mut Context<Workbench>,
    ) -> Option<&'static str> {
        let index = self.database.connection_index(&save.connection)?;
        let connection = &mut self.database.connections[index];
        let query = save.record.id;
        let previous = connection.queries.apply(save.record);
        connection.sync_saved_query_node(query, previous.as_ref());
        if save.mode == QuerySaveMode::Rename {
            return Some("已重命名查询");
        }
        if connection.query_is_dirty(query, cx) {
            return Some(tr("查询已保存，仍有新的未保存修改"));
        }
        if save.mode == QuerySaveMode::SaveAndClose {
            self.finish_close_query(&save.connection, query, cx);
        }
        Some("已保存查询")
    }

    fn copy_query(&mut self, id: &str, query: usize, w: &mut Window, cx: &mut Context<Workbench>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[index];
        let Some(draft) = c.queries.current.get(&query) else {
            return;
        };
        let (database, schema) = (draft.database.clone(), draft.schema.clone());
        let command = c.query_tabs.get(&query).map_or_else(
            || draft.command.clone(),
            |pane| pane.editor.read(cx).value().to_string(),
        );
        self.new_database_query_with_text(id, &database, schema.as_deref(), command, w, cx);
    }

    fn import_query(
        &mut self,
        id: &str,
        parent: Object,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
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
                    wb.database_actions().new_database_query_with_text(
                        &id,
                        database,
                        schema,
                        text.to_owned(),
                        w,
                        cx,
                    );
                }
                Err(error) => wb.query_error("打开查询文件失败", error, cx),
                Ok(None) => {}
            });
        })
        .detach();
    }

    fn export_query(
        &mut self,
        id: &str,
        query: usize,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let c = &self.database.connections[index];
        let Some(draft) = c.queries.current.get(&query) else {
            return;
        };
        let text = c.query_tabs.get(&query).map_or_else(
            || draft.command.clone(),
            |tab| tab.editor.read(cx).value().to_string(),
        );
        let name = draft
            .display_name()
            .replace(['/', '\\', ':', '?', '*', '"', '<', '>', '|'], "_");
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
                    wb.status.message = "已导出查询".into();
                    wb.status.error = false;
                    cx.notify();
                }
                Err(error) => wb.query_error("导出查询失败", error, cx),
                Ok(false) => {}
            });
        })
        .detach();
    }
}

impl Workbench {
    pub(super) fn query_error(
        &mut self,
        label: &str,
        error: anyhow::Error,
        cx: &mut Context<Self>,
    ) {
        self.status.message = format!("{label} · {error:#}");
        self.status.error = true;
        cx.notify();
    }
}
