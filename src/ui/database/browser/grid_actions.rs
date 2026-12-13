use super::*;
use crate::ui::dialogs;
use devkit::database::catalog::quote_identifier;

impl DatabaseState {
    pub(super) fn active_data_page(&self, token: u64) -> Option<(&DatabaseConnection, &TablePage)> {
        let connection = self.connections.get(self.index()?)?;
        let page = connection
            .browse
            .tables
            .get(connection.browse.active_table()?)?;
        (connection.main.connected && page.mode == TableMode::Data && page.token == token)
            .then_some((connection, page))
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui::database) fn table_grid_menu(
        view: &WeakEntity<Workbench>,
        token: u64,
        (row, column): (usize, Option<usize>),
        (columns, values): (&[String], &[Cell]),
        mut menu: PopupMenu,
        window: &mut Window,
        cx: &mut App,
    ) -> PopupMenu {
        let Some(entity) = view.upgrade() else {
            return menu;
        };
        let Some((connection, page)) = entity.read(cx).database.active_data_page(token) else {
            return menu;
        };
        let kind = connection.profile.config.kind();
        let target = TableTarget::new(connection, &page.object);
        let show_find = page.show_find;
        let row_size = page.row_size;
        let locked = page.busy || page.uncertain || page.editor.is_some();
        let refresh_locked =
            page.busy || page.data_pending() || connection.browse.changing_object(&page.object);
        let draft = page.draft.as_ref();
        let writable = !locked
            && draft.is_some_and(|draft| draft.metadata.read_only_reason.is_none())
            && (kind != DriverKind::Mongodb
                || (!page.mongo_view && !page.object.name.starts_with("system.")));
        let can_delete = writable && draft.is_some_and(|draft| draft.can_delete(row));
        let row_editable = writable && draft.is_some_and(|draft| editing::row_editable(draft, row));
        let marked = draft.is_some_and(|draft| draft.is_deleted(row));
        let cell = column.and_then(|column| values.get(column)).cloned();
        let field = column.and_then(|column| columns.get(column)).cloned();
        let edit_column = column.map(|column| {
            if kind == DriverKind::Mongodb {
                0
            } else {
                column
            }
        });
        let editable = writable
            && edit_column
                .is_some_and(|column| draft.is_some_and(|draft| draft.editable(row, column)));
        let (sql_insert, sql_update) = if kind.language() == "sql" {
            draft.map_or((None, None), |draft| sql_for_row(&page.object, draft, row))
        } else {
            (None, None)
        };
        let sql_cell = kind.language() == "sql";
        let binary = column.is_some_and(|column| {
            draft
                .and_then(|draft| draft.metadata.columns.get(column))
                .is_some_and(|col| col.binary)
        }) || matches!(cell, Some(Cell::Binary(_)));
        let filters = kind.has_cell_filters()
            || matches!(
                kind,
                DriverKind::Mongodb | DriverKind::Redis | DriverKind::Elasticsearch
            );
        let copy_result = match (field.as_ref(), cell.as_ref()) {
            (Some(field), Some(cell)) => ResultSet {
                columns: vec![field.clone()],
                rows: vec![vec![cell.clone()]],
                ..Default::default()
            },
            _ => ResultSet {
                columns: columns.to_vec(),
                rows: vec![values.to_vec()],
                ..Default::default()
            },
        };

        let row_clipboard = (sql_cell && column.is_none())
            .then(|| {
                let (values, _) = draft?.copy_values(row)?;
                Some(row_clipboard::RowClipboard::new(
                    columns.to_vec(),
                    values.get(..columns.len())?.to_vec(),
                ))
            })
            .flatten();

        if let Some(column) = edit_column {
            if sql_cell {
                for (label, value, enabled) in [
                    ("设置为空字符串", Cell::Text(String::new()), !binary),
                    ("设置为 NULL", Cell::Null, true),
                ] {
                    menu = menu.item(
                        tree_menu_item(
                            view,
                            label,
                            assets::IconName::SquarePen,
                            move |this, _, cx| {
                                this.database_actions().stage_sql_cell(
                                    token,
                                    row,
                                    column,
                                    value.clone(),
                                    cx,
                                )
                            },
                        )
                        .disabled(!editable || !enabled),
                    );
                }
                let uuid = tree_menu_item(
                    view,
                    "随机 UUID（v4）",
                    assets::IconName::SquarePen,
                    move |this, _, cx| {
                        let value = Cell::Text(uuid::Uuid::new_v4().to_string());
                        this.database_actions()
                            .stage_sql_cell(token, row, column, value, cx);
                    },
                )
                .disabled(!editable || binary);
                let submenu = PopupMenu::build(window, cx, move |menu, _, _| menu.item(uuid));
                menu = menu.item(PopupMenuItem::submenu("生成 UUID", submenu));
            }
        }
        if matches!(kind, DriverKind::Mongodb | DriverKind::Elasticsearch) {
            menu = menu.item(
                tree_menu_item(
                    view,
                    "添加文档…",
                    assets::IconName::Plus,
                    move |this, window, cx| {
                        this.database_actions()
                            .open_database_record(token, None, None, window, cx);
                    },
                )
                .disabled(!writable),
            );
        }
        menu = menu.item(
            tree_menu_item(
                view,
                match kind {
                    DriverKind::Mongodb | DriverKind::Elasticsearch => "编辑文档…",
                    DriverKind::Redis => "编辑键…",
                    _ => "编辑记录…",
                },
                assets::IconName::SquarePen,
                move |this, window, cx| {
                    this.database_actions().open_database_record(
                        token,
                        Some(row),
                        column,
                        window,
                        cx,
                    );
                },
            )
            .disabled(!row_editable),
        );
        let copy = cell
            .as_ref()
            .map_or_else(|| copy_result.to_tsv(false, true), Cell::text);
        let headings = field
            .clone()
            .unwrap_or_else(|| copy_result.to_tsv(true, false));
        menu = menu
            .item(
                tree_menu_item(
                    view,
                    if marked {
                        "撤销删除"
                    } else if kind == DriverKind::Redis {
                        "删除键"
                    } else if matches!(kind, DriverKind::Mongodb | DriverKind::Elasticsearch) {
                        "删除文档"
                    } else {
                        "删除记录"
                    },
                    assets::IconName::Trash,
                    move |this, window, cx| {
                        this.database_actions()
                            .confirm_database_row_delete(token, row, window, cx);
                    },
                )
                .disabled(!can_delete),
            )
            .separator()
            .item(row_clipboard::copy_item(
                "复制",
                copy,
                row_clipboard.clone(),
            ))
            .item(copy_item("复制字段名称", Some(headings)));
        let copy_as = PopupMenu::build(window, cx, move |mut menu, _, _| {
            if sql_cell {
                menu = menu
                    .item(copy_item("INSERT 语句", sql_insert.clone()))
                    .item(copy_item("UPDATE 语句", sql_update.clone()))
                    .separator();
            }
            for (title, headings, values) in [
                ("值（制表符分隔）", false, true),
                ("字段名称（制表符分隔）", true, false),
                ("字段名称和值（制表符分隔）", true, true),
            ] {
                menu = menu.item(row_clipboard::copy_item(
                    title,
                    copy_result.to_tsv(headings, values),
                    if values { row_clipboard.clone() } else { None },
                ));
            }
            menu
        });
        menu = menu.item(PopupMenuItem::submenu("复制为", copy_as));
        if column.is_none() {
            if sql_cell {
                menu = menu
                    .item(
                        tree_menu_item(
                            view,
                            "粘贴整行",
                            assets::IconName::Copy,
                            move |this, _, cx| {
                                this.database_actions()
                                    .paste_table_rows(token, Some(row), cx)
                            },
                        )
                        .disabled(!can_delete || marked),
                    )
                    .item(
                        tree_menu_item(
                            view,
                            "粘贴为新记录",
                            assets::IconName::Plus,
                            move |this, _, cx| {
                                this.database_actions().paste_table_rows(token, None, cx)
                            },
                        )
                        .disabled(!writable),
                    );
            }
            let owner = view.clone();
            let heights = PopupMenu::build(window, cx, move |mut menu, _, _| {
                for (label, size) in [
                    ("紧凑", ComponentSize::XSmall),
                    ("标准", ComponentSize::Small),
                    ("宽松", ComponentSize::Large),
                ] {
                    menu = menu.item(
                        tree_menu_item(
                            &owner,
                            label,
                            assets::IconName::Table,
                            move |this, _, cx| {
                                if let Some(table) = this
                                    .database
                                    .active_database_table_mut()
                                    .filter(|table| table.token == token)
                                {
                                    table.row_size = size;
                                    cx.notify();
                                }
                            },
                        )
                        .checked(size == row_size),
                    );
                }
                menu
            });
            menu = menu.item(PopupMenuItem::submenu("设置行高", heights));
        }
        if let (Some(column), Some(cell), Some(field)) = (column, cell, field) {
            if sql_cell {
                menu = menu.item(
                    tree_menu_item(
                        view,
                        "粘贴",
                        assets::IconName::Copy,
                        move |this, _, cx| {
                            if let Some(value) =
                                cx.read_from_clipboard().and_then(|item| item.text())
                            {
                                this.database_actions().stage_sql_cell(
                                    token,
                                    row,
                                    column,
                                    Cell::Text(value),
                                    cx,
                                );
                            }
                        },
                    )
                    .disabled(!editable || binary),
                );
            }
            let bytes = match &cell {
                Cell::Binary(bytes) => bytes.clone(),
                _ => cell.text().into_bytes(),
            };
            menu = menu.item(
                tree_menu_item(
                    view,
                    "保存数据为…",
                    assets::IconName::Download,
                    move |this, window, cx| {
                        this.database_actions().save_grid_bytes(
                            if binary { "cell.bin" } else { "cell.txt" },
                            bytes.clone(),
                            window,
                            cx,
                        );
                    },
                )
                .disabled(matches!(cell, Cell::Null)),
            );
            if filters {
                menu = menu.separator().item(tree_menu_item(
                    view,
                    "显示/隐藏筛选及排序",
                    assets::IconName::Search,
                    move |this, _, cx| {
                        this.database_actions()
                            .set_table_find_visible(token, !show_find, cx)
                    },
                ));
            }
            if kind.has_cell_filters() {
                menu = Self::sql_cell_find_menu(view, token, (field, cell), menu, window, cx);
            } else if kind == DriverKind::Mongodb {
                menu = Self::mongo_cell_find_menu(view, target, row, field, menu, window, cx);
            }
        }
        menu.item(
            tree_menu_item(
                view,
                "刷新",
                assets::IconName::RefreshCw,
                move |this, window, cx| {
                    if this.database.active_data_page(token).is_some() {
                        this.database_actions()
                            .refresh_database_table(0, window, cx);
                    }
                },
            )
            .disabled(refresh_locked),
        )
    }
}

impl DatabaseActions<'_> {
    pub(super) fn set_table_find_visible(
        &mut self,
        token: u64,
        visible: bool,
        cx: &mut Context<Workbench>,
    ) {
        if let Some(table) = self
            .database
            .active_database_table_mut()
            .filter(|table| table.token == token)
        {
            table.show_find = visible;
            cx.notify();
        }
    }

    pub(super) fn save_grid_bytes(
        &mut self,
        filename: &str,
        bytes: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let prompt = dialogs::save_file(filename, cx);
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let Some(path) = prompt.await? else {
                    return Ok(false);
                };
                cx.background_spawn(async move {
                    use std::io::Write;
                    let parent = path.parent().context("缺少保存目录")?;
                    let mut file = tempfile::NamedTempFile::new_in(parent)?;
                    file.write_all(&bytes)?;
                    file.persist(path)?;
                    Ok::<_, anyhow::Error>(true)
                })
                .await
            }
            .await;
            let _ = view.update_in(cx, |this, _, cx| {
                match result {
                    Ok(true) => {
                        this.status.message = "已保存数据".into();
                        this.status.error = false;
                    }
                    Err(error) => {
                        this.status.message = format!("保存数据失败 · {error:#}");
                        this.status.error = true;
                    }
                    Ok(false) => return,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn copy_item(label: &str, value: Option<String>) -> PopupMenuItem {
    let disabled = value.is_none();
    PopupMenuItem::new(label.to_owned())
        .on_click(move |_, _, cx| {
            if let Some(value) = &value {
                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
            }
        })
        .disabled(disabled)
}

fn sql_for_row(
    table: &TableRef,
    draft: &TableDraft,
    row: usize,
) -> (Option<String>, Option<String>) {
    let Some((values, original)) = draft.copy_values(row) else {
        return (None, None);
    };
    let kind = draft.kind;
    let Ok(table) = table.qualified_name(kind) else {
        return (None, None);
    };
    let literal = |cell: &Cell| match cell {
        Cell::Null => "NULL".into(),
        Cell::Binary(bytes) if kind == DriverKind::Postgres => {
            format!("decode('{}', 'hex')", hex::encode(bytes))
        }
        Cell::Binary(bytes) => format!("X'{}'", hex::encode(bytes)),
        Cell::Text(value)
            if kind == DriverKind::Mysql && value.chars().any(|c| c == '\\' || c.is_control()) =>
        {
            format!(
                "CONVERT(X'{}' USING utf8mb4)",
                hex::encode(value.as_bytes())
            )
        }
        Cell::Text(value) if kind == DriverKind::Sqlite && value.contains('\0') => {
            format!("CAST(X'{}' AS TEXT)", hex::encode(value.as_bytes()))
        }
        Cell::Text(value) if kind == DriverKind::Postgres => {
            format!("E'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
        }
        Cell::Text(value) => format!("'{}'", value.replace('\'', "''")),
    };
    let columns = &draft.metadata.columns;
    let visible = columns.len().saturating_sub(draft.metadata.hidden_columns);
    let pairs = columns
        .iter()
        .take(visible)
        .zip(values)
        .filter_map(|(column, value)| match value {
            EditValue::Value(value) if !column.generated => {
                Some((quote_identifier(kind, &column.name), literal(value)))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    if pairs.is_empty() {
        return (None, None);
    }
    let names = pairs
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let values = pairs
        .iter()
        .map(|(_, value)| value.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let insert = format!("INSERT INTO {table} ({names}) VALUES ({values});");
    let keys = &draft.metadata.primary_key;
    let update = original
        .filter(|original| draft.metadata.has_row_key(original))
        .map(|original| {
            let predicate = keys
                .iter()
                .map(|&i| {
                    format!(
                        "{} = {}",
                        quote_identifier(kind, &columns[i].name),
                        literal(&original[i])
                    )
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            let assignments = pairs
                .iter()
                .map(|(name, value)| format!("{name} = {value}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("UPDATE {table} SET {assignments} WHERE {predicate};")
        });
    (Some(insert), update)
}
