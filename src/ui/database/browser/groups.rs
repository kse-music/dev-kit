use super::*;

impl Workbench {
    pub(super) fn move_database_connection(
        &mut self,
        id: &str,
        group: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if group
            .as_ref()
            .is_some_and(|id| !self.database.groups.iter().any(|group| &group.id == id))
        {
            return;
        }
        if let Some(connection) = self
            .database
            .connections
            .iter_mut()
            .find(|connection| connection.profile.id == id)
        {
            connection.profile.group = group;
            self.persist(cx);
            cx.notify();
        }
    }
}

impl DatabaseActions<'_> {
    pub(super) fn open_database_group(
        &mut self,
        id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let name = id
            .as_ref()
            .and_then(|id| self.database.groups.iter().find(|group| &group.id == id))
            .map(|group| group.name.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(name)
                .placeholder(tr("分组名称"))
        });
        let subscription = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if !this
                .database
                .group_editor
                .as_ref()
                .is_some_and(|editor| &editor.name == input)
            {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => this.save_database_group(window, cx),
                InputEvent::Blur => {
                    this.database.group_editor = None;
                    cx.notify();
                }
                _ => {}
            }
        });
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        if id.is_none() {
            self.database
                .sidebar
                .scroll
                .scroll_to_item(self.database.groups.len());
        }
        self.database.group_editor = Some(GroupEditor {
            member: None,
            id,
            name: input,
            error: String::new(),
            _subscription: subscription,
        });
        cx.notify();
    }
}

impl Workbench {
    fn save_database_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.database.group_editor else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            form.error = "分组名称不能为空".into();
            cx.notify();
            return;
        }
        if self
            .database
            .groups
            .iter()
            .any(|group| group.name == name && Some(&group.id) != form.id.as_ref())
        {
            form.error = "分组名称已存在".into();
            cx.notify();
            return;
        }
        if let Some(id) = &form.id {
            if let Some(group) = self
                .database
                .groups
                .iter_mut()
                .find(|group| &group.id == id)
            {
                group.name = name;
            }
        } else {
            let id = format!("group-{:016x}", rand::random::<u64>());
            self.database.groups.push(ConnectionGroup {
                id: id.clone(),
                name,
                collapsed: false,
            });
            if let Some(member) = &form.member
                && let Some(connection) = self
                    .database
                    .connections
                    .iter_mut()
                    .find(|c| &c.profile.id == member)
            {
                connection.profile.group = Some(id.clone());
            }
            self.database.selected_group = Some(id);
        }
        self.database.group_editor = None;
        self.database.sidebar.group_focus.focus(window, cx);
        self.persist(cx);
        cx.notify();
    }
}

impl DatabaseActions<'_> {
    fn remove_database_group(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self.database.group_delete_prompt {
            return;
        }
        let Some(group) = self.database.groups.iter().find(|group| group.id == id) else {
            return;
        };
        let members = self
            .database
            .connections
            .iter()
            .filter(|c| c.profile.group.as_deref() == Some(id));
        let busy = members.clone().any(DatabaseConnection::working);
        let member_ids: Vec<_> = members
            .map(|connection| connection.profile.id.clone())
            .collect();
        let answer = if busy {
            dialogs::confirm(
                "暂时无法删除分组",
                "组内连接有正在进行的操作，请在操作结束后删除。",
                None,
                "知道了",
                window,
                cx,
            )
        } else {
            let count = member_ids.len();
            let detail = if count == 0 {
                "此分组为空。".to_owned()
            } else {
                format!(
                    "将一并删除组内 {count} 个本地连接配置，关闭这些会话并丢弃命令草稿和未提交的表数据改动。服务器上的数据会保留。"
                )
            };
            dialogs::confirm(
                format!("删除分组“{}”？", group.name),
                detail,
                Some("取消"),
                "删除分组",
                window,
                cx,
            )
        };
        self.database.group_delete_prompt = true;
        let id = id.to_owned();
        cx.spawn_in(window, async move |view, cx| {
            let confirmed = answer.await.unwrap_or(false);
            let _ = view.update_in(cx, |this, window, cx| {
                let db = &mut this.database;
                db.group_delete_prompt = false;
                if busy || !confirmed {
                    return;
                }
                let members = db
                    .connections
                    .iter()
                    .filter(|c| c.profile.group.as_ref() == Some(&id));
                if members.clone().any(DatabaseConnection::working)
                    || members.map(|c| &c.profile.id).ne(&member_ids)
                {
                    this.database_actions()
                        .remove_database_group(&id, window, cx);
                    return;
                }
                this.save_database_removal(member_ids.into_iter().collect(), Some(id), window, cx);
            });
        })
        .detach();
    }
}

impl DatabaseView<'_> {
    pub(super) fn database_group_row(
        &self,
        index: usize,
        query: &str,
        cx: &mut Context<Workbench>,
    ) -> Option<AnyElement> {
        let palette = Palette::new(self.dark);
        let group = &self.database.groups[index];
        let group_matches = query.is_empty() || group.name.to_lowercase().contains(query);
        let mut members = self
            .database
            .connections
            .iter()
            .enumerate()
            .filter(|(_, connection)| {
                connection.profile.group.as_ref() == Some(&group.id)
                    && (group_matches || connection.matches_search(query))
            })
            .peekable();
        if !group_matches && members.peek().is_none() {
            return None;
        }
        let collapsed = if query.is_empty() {
            group.collapsed
        } else {
            self.database
                .sidebar
                .search_collapsed_groups
                .contains(&group.id)
        };
        let destination = group.id.clone();
        let header = if let Some(editor) = self
            .database
            .group_editor
            .as_ref()
            .filter(|e| e.id.as_ref() == Some(&group.id))
        {
            Self::database_group_input(editor, collapsed)
        } else {
            self.database_group_header(index, collapsed, cx)
        };
        let mut body = div()
            .id(("database-group", index))
            .test_support()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(palette.background)
            .drag_over::<ConnectionDrag>(move |style, _, _, _| {
                style.border_color(palette.accent).bg(palette.tint)
            })
            .on_drop(cx.listener(move |this, payload: &ConnectionDrag, _, cx| {
                this.move_database_connection(&payload.id, Some(destination.clone()), cx)
            }))
            .child(header);
        if !collapsed {
            body = body.child(
                div()
                    .pl_3()
                    .children(members.map(|(index, _)| self.database_connection_row(index, cx))),
            );
        }
        Some(body.into_any_element())
    }
}

impl Workbench {
    fn select_database_group(
        &mut self,
        id: &str,
        toggle: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.database.selected_group = Some(id.to_owned());
        self.database.sidebar.group_focus.focus(window, cx);
        if toggle {
            if !self
                .database
                .sidebar
                .search
                .read(cx)
                .value()
                .trim()
                .is_empty()
            {
                let collapsed = &mut self.database.sidebar.search_collapsed_groups;
                if !collapsed.remove(id) {
                    collapsed.insert(id.to_owned());
                }
            } else if let Some(group) = self.database.groups.iter_mut().find(|group| group.id == id)
            {
                group.collapsed = !group.collapsed;
                self.persist(cx);
            }
        }
        cx.notify();
    }
}

impl DatabaseView<'_> {
    fn database_group_header(
        &self,
        index: usize,
        collapsed: bool,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let palette = Palette::new(self.dark);
        let group = &self.database.groups[index];
        let click_id = group.id.clone();
        let toggle_id = group.id.clone();
        let select_id = group.id.clone();
        let menu_group = group.id.clone();
        let rename = group.id.clone();
        let refresh = group.id.clone();
        let delete = group.id.clone();
        let focus = self.database.sidebar.group_focus.clone();
        let selected = self.database.selected_group.as_ref() == Some(&group.id);
        let view = cx.entity().downgrade();
        div()
            .id(SharedString::from(format!("database-group-header-{index}")))
            .test_support()
            .key_context("DatabaseFolder")
            .when(selected, |el| el.track_focus(&focus))
            .on_action(
                cx.listener(move |this, _: &RenameDatabaseGroup, window, cx| {
                    this.database_actions()
                        .open_database_group(Some(rename.clone()), window, cx)
                }),
            )
            .on_action(cx.listener(move |this, _: &RefreshDatabase, window, cx| {
                this.database_actions()
                    .refresh_database_tree(Some(&refresh), window, cx)
            }))
            .on_action(
                cx.listener(move |this, _: &DeleteDatabaseGroup, window, cx| {
                    this.database_actions()
                        .remove_database_group(&delete, window, cx)
                }),
            )
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .min_h(TREE_ROW_HEIGHT)
            .cursor_pointer()
            .bg(if selected {
                palette.tint
            } else {
                palette.background
            })
            .child(
                div()
                    .id(("database-group-disclosure", index))
                    .test_support()
                    .w(px(16.))
                    .flex_none()
                    .self_stretch()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        action_icon(
                            if collapsed {
                                assets::IconName::ChevronRight
                            } else {
                                assets::IconName::ChevronDown
                            },
                            true,
                        )
                        .size(px(12.)),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if event.click_count() == 1 {
                            this.select_database_group(&toggle_id, true, window, cx);
                        }
                    })),
            )
            .child(database_group_icon(collapsed))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .text_size(ui_px(12.))
                    .child(group.name.clone()),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.select_database_group(&select_id, false, window, cx);
                    window.prevent_default();
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.select_database_group(&click_id, event.click_count() == 2, window, cx);
            }))
            .context_menu(move |menu, _, _| {
                tree_menu(
                    &view,
                    Some(menu_group.clone()),
                    menu.action_context(focus.clone()),
                )
            })
            .into_any_element()
    }
    pub(super) fn database_group_input(editor: &GroupEditor, collapsed: bool) -> AnyElement {
        div()
            .id("database-group-editor")
            .test_support()
            .flex()
            .flex_col()
            .px_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(database_group_icon(collapsed))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&editor.name).small()),
                    ),
            )
            .when(!editor.error.is_empty(), |el| {
                el.child(
                    div()
                        .text_color(rgb(0xe58b98))
                        .text_size(ui_px(12.))
                        .child(editor.error.clone()),
                )
            })
            .into_any_element()
    }
}
