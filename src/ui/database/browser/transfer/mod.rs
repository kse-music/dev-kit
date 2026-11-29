use super::*;
use crate::ui::dialogs;
use devkit::database::catalog::transfer::{Format, Transfer};
use gpui_kit::component::WindowExt;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
enum Direction {
    Import,
    Export,
}

impl Direction {
    fn title(self) -> &'static str {
        match self {
            Self::Import => "导入表数据",
            Self::Export => "导出表数据",
        }
    }
}

impl TableTarget {
    pub(super) fn sql_view_export_item(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        connection: &DatabaseConnection,
    ) -> PopupMenu {
        let target = self.clone();
        menu.item(
            tree_menu_item(
                view,
                "导出数据…",
                assets::IconName::Download,
                move |wb, w, cx| {
                    wb.choose_transfer_format(target.clone(), Direction::Export, w, cx)
                },
            )
            .disabled(!self.can_change(connection)),
        )
    }

    pub(super) fn dump_menu(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        enabled: bool,
        tables_only: bool,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let view = view.clone();
        let target = self.clone();
        menu.submenu("转储 SQL 文件", window, cx, move |mut menu, _, _| {
            let labels = if tables_only {
                ["表结构和数据…", "仅表结构…"]
            } else {
                ["结构和数据…", "仅结构…"]
            };
            for (label, data) in labels.into_iter().zip([true, false]) {
                let target = target.clone();
                menu = menu.item(
                    tree_menu_item(
                        &view,
                        label,
                        assets::IconName::Download,
                        move |wb, w, cx| wb.export_sql(target.clone(), data, w, cx),
                    )
                    .disabled(!enabled),
                );
            }
            menu
        })
    }

    pub(super) fn transfer_menu(
        &self,
        view: &WeakEntity<Workbench>,
        connection: &DatabaseConnection,
        menu: PopupMenu,
    ) -> PopupMenu {
        let disabled = !self.can_change(connection);
        let mut menu = menu.separator();
        for (direction, label, icon) in [
            (Direction::Import, "导入数据…", assets::IconName::Upload),
            (Direction::Export, "导出数据…", assets::IconName::Download),
        ] {
            let target = self.clone();
            menu = menu.item(
                tree_menu_item(view, label, icon, move |this, window, cx| {
                    this.choose_transfer_format(target.clone(), direction, window, cx);
                })
                .disabled(disabled),
            );
        }
        menu
    }

    fn transfer_connection<'a>(
        &self,
        view: &'a Workbench,
        direction: Direction,
    ) -> anyhow::Result<&'a DatabaseConnection> {
        let connection = self
            .connection(view)
            .context("连接已关闭或重新打开，请重新选择表")?;
        let table = Object::Table(self.table.clone());
        let nodes = &connection.browse.nodes;
        let kind = connection.profile.config.kind();
        let export_view = matches!(direction, Direction::Export)
            && match kind {
                DriverKind::Mysql => Node::find(
                    nodes,
                    &Object::CatalogItem {
                        database: self.table.database.clone(),
                        section: Section::Views,
                        procedure: false,
                        name: self.table.name.clone(),
                    },
                )
                .is_some(),
                DriverKind::Postgres => [Section::Views, Section::MaterializedViews]
                    .into_iter()
                    .any(|section| {
                        Node::find(
                            nodes,
                            &Object::PgRelation {
                                table: self.table.clone(),
                                section,
                            },
                        )
                        .is_some()
                    }),
                _ => false,
            };
        anyhow::ensure!(
            matches!(kind, DriverKind::Mysql | DriverKind::Postgres)
                && (Node::find(nodes, &table).is_some() || export_view),
            "请刷新并重新选择目标对象"
        );
        anyhow::ensure!(
            self.can_change(connection),
            "请等待当前操作结束，并先提交或撤销表的暂存改动"
        );
        Ok(connection)
    }
}

impl Workbench {
    pub(super) fn database_table_transfer_buttons(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let target = TableTarget::new(connection, &table.object);
        let kind = connection.profile.config.kind();
        let sql_transfer = matches!(kind, DriverKind::Mysql | DriverKind::Postgres);
        let mongo = kind == DriverKind::Mongodb;
        let busy = !connection.main.connected
            || table.busy
            || table.data_pending()
            || connection.browse.changing_object(&table.object);
        let import_enabled = !busy
            && target.can_change(connection)
            && ((sql_transfer && !table.mysql_view && !table.pg_relation)
                || (mongo && connection.mongo_collection_can_change(&table.object)));
        let export_enabled = !busy
            && if sql_transfer || mongo {
                target.can_change(connection)
            } else {
                !table.grid.read(cx).delegate().data.columns.is_empty()
            };
        let import = target.clone();
        let grid = table.grid.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Button::new("database-table-import")
                    .small()
                    .ghost()
                    .label("导入…")
                    .icon(Icon::new(assets::IconName::Upload).size(px(14.)))
                    .disabled(!import_enabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if mongo {
                            this.choose_mongo_format(import.clone(), true, window, cx);
                        } else {
                            this.choose_transfer_format(
                                import.clone(),
                                Direction::Import,
                                window,
                                cx,
                            );
                        }
                    })),
            )
            .child(
                Button::new("database-table-export")
                    .small()
                    .ghost()
                    .label(if sql_transfer || mongo {
                        "导出…"
                    } else {
                        "导出本页…"
                    })
                    .icon(Icon::new(assets::IconName::Download).size(px(14.)))
                    .disabled(!export_enabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if mongo {
                            this.choose_mongo_format(target.clone(), false, window, cx);
                        } else if sql_transfer {
                            this.choose_transfer_format(
                                target.clone(),
                                Direction::Export,
                                window,
                                cx,
                            );
                        } else {
                            let bytes = grid.read(cx).delegate().data.tsv().into_bytes();
                            this.save_grid_bytes("table-page.tsv", bytes, window, cx);
                        }
                    })),
            )
    }

    pub(super) fn export_sql_view(
        &mut self,
        target: TableTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choose_transfer_format(target, Direction::Export, w, cx);
    }
    fn export_sql(
        &mut self,
        target: TableTarget,
        data: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = target.connection(self) else {
            return;
        };
        let kind = connection.profile.config.kind();
        let source_name = if target.table.name.is_empty() {
            &target.table.database
        } else {
            &target.table.name
        };
        let name: String = source_name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let prompt = dialogs::save_file(&format!("{name}.sql"), cx);
        cx.spawn_in(window, async move |view, cx| {
            let path = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let result = match path {
                    Ok(Some(path)) => this.run_transfer_request(
                        target.clone(),
                        if kind == DriverKind::Postgres {
                            BrowseRequest::PgDump {
                                table: target.table,
                                path,
                                data,
                            }
                        } else if kind == DriverKind::Sqlite {
                            BrowseRequest::SqliteDump {
                                table: (!target.table.name.is_empty())
                                    .then(|| target.table.name.clone()),
                                path,
                                data,
                            }
                        } else {
                            BrowseRequest::Mysql(if target.table.name.is_empty() {
                                MysqlRequest::DumpDatabaseTables {
                                    database: target.table.database,
                                    path,
                                    data,
                                }
                            } else {
                                MysqlRequest::Dump {
                                    table: target.table,
                                    path,
                                    data,
                                }
                            })
                        },
                        Direction::Export,
                        window,
                        cx,
                    ),
                    Ok(None) => return,
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    this.transfer_error(Direction::Export, &error, cx);
                }
            });
        })
        .detach();
    }
    fn choose_transfer_format(
        &mut self,
        target: TableTarget,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connection = match target.transfer_connection(self, direction) {
            Ok(connection) => connection,
            Err(error) => {
                self.transfer_error(direction, &error, cx);
                return;
            }
        };
        let destination = format!("{} · {}", connection.profile.name, target.table.label());
        let mysql = connection.profile.config.kind() == DriverKind::Mysql;
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .centered()
                .title(direction.title())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(destination.clone())
                        .child(match direction {
                            Direction::Import if mysql => r"首行须为列名。CSV、TSV 中的 \N 表示 NULL，Excel 读取第一张工作表。",
                            Direction::Import => "首行须为列名。Excel 读取第一张工作表。",
                            Direction::Export => "导出所有可见行，首行写入列名。",
                        }),
                )
                .footer(
                    div().flex().flex_wrap().justify_end().gap_2().children(
                        [
                            (Format::Csv, "pg-transfer-csv", "CSV（逗号分隔）"),
                            (Format::Tsv, "pg-transfer-tsv", "TSV（制表符分隔）"),
                            (Format::Xlsx, "pg-transfer-xlsx", "Excel（.xlsx）"),
                        ]
                        .map(|(format, id, label)| {
                            let view = view.clone();
                            let target = target.clone();
                            Button::new(id).label(label).on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                let _ = view.update(cx, |this, cx| {
                                    this.prompt_transfer_file(
                                        target.clone(),
                                        direction,
                                        format,
                                        window,
                                        cx,
                                    );
                                });
                            })
                        }),
                    ),
                )
        });
    }

    fn prompt_transfer_file(
        &mut self,
        target: TableTarget,
        direction: Direction,
        format: Format,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = match direction {
            Direction::Import => dialogs::open_file(
                match format {
                    Format::Csv => "选择 CSV 文件",
                    Format::Tsv => "选择 TSV 文件",
                    Format::Xlsx => "选择 Excel 工作簿",
                },
                cx,
            ),
            Direction::Export => {
                let name: String = target
                    .table
                    .name
                    .chars()
                    .map(|c| {
                        if c.is_alphanumeric() || matches!(c, '-' | '_') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                dialogs::save_file(&format!("table-{name}.{}", format.extension()), cx)
            }
        };
        cx.spawn_in(window, async move |view, cx| {
            let result = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let result = match result {
                    Ok(None) => return,
                    Ok(Some(path)) => match direction {
                        Direction::Import => {
                            this.confirm_sql_import(target, path, format, window, cx)
                        }
                        Direction::Export => this.run_sql_transfer(
                            target,
                            Transfer::Export { path, format },
                            direction,
                            window,
                            cx,
                        ),
                    },
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    this.transfer_error(direction, &error, cx);
                }
            });
        })
        .detach();
    }

    fn confirm_sql_import(
        &mut self,
        target: TableTarget,
        path: PathBuf,
        format: Format,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let connection = target.transfer_connection(self, Direction::Import)?;
        if self.database.table_change_prompt {
            return Ok(());
        }
        let filename = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        let detail = format!(
            "{} · {}\n{}\n按列名追加数据，已有记录会保留。校验失败时整批回滚。",
            connection.profile.name,
            target.table.label(),
            filename
        );
        let direction = Direction::Import;
        let answer = dialogs::confirm(
            direction.title(),
            detail,
            Some("取消"),
            "开始导入",
            window,
            cx,
        );
        self.database.table_change_prompt = true;
        cx.spawn_in(window, async move |view, cx| {
            let confirmed = answer.await.unwrap_or(false);
            let _ = view.update_in(cx, |this, window, cx| {
                this.database.table_change_prompt = false;
                if confirmed
                    && let Err(error) = this.run_sql_transfer(
                        target,
                        Transfer::Import { path, format },
                        direction,
                        window,
                        cx,
                    )
                {
                    this.transfer_error(direction, &error, cx);
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    fn run_sql_transfer(
        &mut self,
        target: TableTarget,
        transfer: Transfer,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let connection = target.transfer_connection(self, direction)?;
        let request = if connection.profile.config.kind() == DriverKind::Mysql {
            BrowseRequest::MysqlTransfer {
                table: target.table.clone(),
                transfer,
            }
        } else {
            BrowseRequest::PgTransfer {
                table: target.table.clone(),
                transfer,
            }
        };
        self.run_transfer_request(target, request, direction, window, cx)
    }

    fn run_transfer_request(
        &mut self,
        target: TableTarget,
        request: BrowseRequest,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let connection = if matches!(
            &request,
            BrowseRequest::Mysql(
                MysqlRequest::DumpDatabaseTables { .. } | MysqlRequest::Dump { .. }
            ) | BrowseRequest::SqliteDump { .. }
                | BrowseRequest::PgDump { .. }
        ) {
            target
                .connection(self)
                .filter(|c| {
                    c.catalog_scope_ready(Some(&target.table.database))
                        && (target.table.name.is_empty()
                            || Node::find(&c.browse.nodes, &Object::Table(target.table.clone()))
                                .is_some())
                })
                .context("请重新打开目标库后再转储")?
        } else {
            target.transfer_connection(self, direction)?
        };
        let response = connection
            .browse
            .session
            .as_ref()
            .context("浏览会话已关闭")?
            .load(request)?;
        let index = self.database.connection_index(&target.connection).unwrap();
        let browse = &mut self.database.connections[index].browse;
        browse.changing_table = Some(target.table.clone());
        if let Some(table) = browse
            .tables
            .iter_mut()
            .find(|table| table.object == target.table)
        {
            table.busy = true;
        }
        self.status = format!("正在{}…", direction.title());
        self.status_error = false;
        cx.spawn_in(window, async move |view, cx| {
            let reply = response
                .await
                .context(match direction {
                    Direction::Import => "导入结果未确认，请刷新表核对后再操作",
                    Direction::Export => "导出会话意外结束",
                })
                .and_then(|reply| reply);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this
                    .database
                    .connection_index(&target.connection)
                    .filter(|&i| this.database.connections[i].generation == target.generation)
                else {
                    return;
                };
                let browse = &mut this.database.connections[index].browse;
                browse.changing_table = None;
                if let Some(table) = browse
                    .tables
                    .iter_mut()
                    .find(|table| table.object == target.table)
                {
                    table.busy = false;
                }
                match reply {
                    Ok(BrowseReply::MysqlImported(count) | BrowseReply::PgImported(count)) => {
                        this.status = format!("已导入 {count} 行");
                        this.status_error = false;
                        this.load_database_table(
                            target.connection,
                            target.table,
                            TableMode::Data,
                            0,
                            window,
                            cx,
                        );
                    }
                    Ok(
                        BrowseReply::MysqlExported
                        | BrowseReply::PgExported
                        | BrowseReply::SqliteExported,
                    ) => {
                        this.status = "表数据已导出".into();
                        this.status_error = false;
                    }
                    Err(error) => this.transfer_error(direction, &error, cx),
                    _ => this.transfer_error(
                        direction,
                        &anyhow::anyhow!("数据库返回了不匹配的结果"),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn transfer_error(
        &mut self,
        direction: Direction,
        error: &anyhow::Error,
        cx: &mut Context<Self>,
    ) {
        self.status = format!("{}失败 · {error}", direction.title());
        self.status_error = true;
        cx.notify();
    }
}
