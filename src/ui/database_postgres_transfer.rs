use super::*;
use crate::ui::dialogs;
use devkit::database::catalog::postgres_transfer::{Format, Transfer};
use gpui_kit::component::WindowExt;

#[cfg(test)]
#[path = "database_postgres_transfer_tests.rs"]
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
    ) -> anyhow::Result<&'a DatabaseConnection> {
        let connection = self
            .connection(view)
            .context("连接已关闭或重新打开，请重新选择表")?;
        anyhow::ensure!(
            matches!(
                connection.profile.config.kind(),
                DriverKind::Mysql | DriverKind::Postgres
            ) && Node::find(&connection.browse.nodes, &Object::Table(self.table.clone())).is_some(),
            "请刷新并重新选择数据表"
        );
        anyhow::ensure!(
            self.can_change(connection),
            "请等待当前操作结束，并先提交或撤销表的暂存改动"
        );
        Ok(connection)
    }
}

impl Workbench {
    pub(super) fn export_mysql_sql(
        &mut self,
        target: TableTarget,
        data: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let prompt = dialogs::save_file(&format!("{name}.sql"), cx);
        cx.spawn_in(window, async move |view, cx| {
            let path = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let result = match path {
                    Ok(Some(path)) => this.run_transfer_request(
                        target.clone(),
                        BrowseRequest::Mysql(MysqlRequest::Dump {
                            table: target.table,
                            path,
                            data,
                        }),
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
        let connection = match target.transfer_connection(self) {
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
        let connection = target.transfer_connection(self)?;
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
        let connection = target.transfer_connection(self)?;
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
        let connection = target.transfer_connection(self)?;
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
                    Ok(BrowseReply::MysqlExported | BrowseReply::PgExported) => {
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
