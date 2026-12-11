use super::*;
use devkit::database::catalog::quote_identifier;

impl TableTarget {
    pub(super) fn maintenance_menu(
        &self,
        view: &WeakEntity<Workbench>,
        kind: DriverKind,
        menu: PopupMenu,
        enabled: bool,
        writable: bool,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let table = !self.table.name.is_empty();
        let reload = kind == DriverKind::Mysql && !table;
        let name = quote_identifier(kind, &self.table.name);
        let qualified = if table && kind.language() == "sql" {
            let Ok(name) = self.table.qualified_name(kind) else {
                return menu;
            };
            name
        } else {
            String::new()
        };
        let target = self.clone();
        let view = view.clone();
        menu.submenu(
            if reload { "重载" } else { "维护" },
            window,
            cx,
            move |mut menu, window, cx| {
                let make_item = || {
                    let target = target.clone();
                    let view = view.clone();
                    move |label: &'static str, command: String, changes: bool| {
                        let target = target.clone();
                        tree_menu_item(
                            &view,
                            label,
                            assets::IconName::Database,
                            move |wb, w, cx| {
                                wb.confirm_maintenance(
                                    target.clone(),
                                    label,
                                    command.clone(),
                                    changes,
                                    w,
                                    cx,
                                );
                            },
                        )
                        .disabled(!enabled || (changes && !writable))
                    }
                };
                let item = make_item();
                match kind {
                    DriverKind::Mysql if reload => {
                        for (label, object) in [
                            ("权限", "PRIVILEGES"),
                            ("主机", "HOSTS"),
                            ("日志文件", "LOGS"),
                            ("状态", "STATUS"),
                            ("表", "TABLES"),
                        ] {
                            menu = menu.item(item(label, format!("FLUSH {object}"), true));
                        }
                    }
                    DriverKind::Mysql => {
                        menu =
                            menu.item(item("分析表…", format!("ANALYZE TABLE {qualified}"), true));
                        for (label, verb, levels) in [
                            (
                                "检查表",
                                "CHECK",
                                &[
                                    ("常规…", ""),
                                    ("快速 (Quick)…", " QUICK"),
                                    ("快 (Fast)…", " FAST"),
                                    ("中等…", " MEDIUM"),
                                    ("扩展…", " EXTENDED"),
                                ][..],
                            ),
                            (
                                "修复表",
                                "REPAIR",
                                &[("常规…", ""), ("快速…", " QUICK"), ("扩展…", " EXTENDED")][..],
                            ),
                        ] {
                            let choices = levels
                                .iter()
                                .map(|(level, option)| {
                                    (
                                        *level,
                                        format!("{verb} TABLE {qualified}{option}"),
                                        verb == "REPAIR",
                                    )
                                })
                                .collect::<Vec<_>>();
                            let subitem = make_item();
                            menu = menu.submenu(label, window, cx, move |mut m, _, _| {
                                for (level, sql, changes) in &choices {
                                    m = m.item(subitem(level, sql.clone(), *changes))
                                }
                                m
                            });
                        }
                        menu = menu
                            .item(item("优化表…", format!("OPTIMIZE TABLE {qualified}"), true))
                            .item(item(
                                "获取行的总数",
                                format!("SELECT COUNT(*) AS total FROM {qualified}"),
                                false,
                            ));
                    }
                    DriverKind::Oracle if table => {
                        let owner=target.table.schema.as_deref().unwrap_or("").replace('\'',"''");
                        let object=target.table.name.replace('\'',"''");
                        menu=menu.item(item("分析表…",format!("BEGIN SYS.DBMS_STATS.GATHER_TABLE_STATS('{owner}','{object}'); END;"),true))
                            .item(item("获取行的总数",format!("SELECT COUNT(*) AS total FROM {qualified}"),false));
                    }
                    DriverKind::Dameng => {
                        menu = menu
                            .item(item(
                                "重建普通索引…",
                                target.table.dameng_index_maintenance(true),
                                true,
                            ))
                            .item(item(
                                "整理普通索引…",
                                target.table.dameng_index_maintenance(false),
                                true,
                            ));
                        let owner = target.table.database.replace('\'', "''");
                        let object = target.table.name.replace('\'', "''");
                        if table {
                            menu = menu
                                .item(item(
                                    "分析表…",
                                    format!(
                                        "CALL DBMS_STATS.GATHER_TABLE_STATS('{owner}','{object}')"
                                    ),
                                    true,
                                ))
                                .item(item(
                                    "获取行的总数",
                                    format!("SELECT COUNT(*) AS total FROM {qualified}"),
                                    false,
                                ));
                        } else {
                            menu = menu.item(item(
                                "分析模式…",
                                format!("CALL DBMS_STATS.GATHER_SCHEMA_STATS('{owner}')"),
                                true,
                            ));
                        }
                    }
                    DriverKind::Postgres => {
                        let scope = if table {
                            format!(" {qualified}")
                        } else {
                            String::new()
                        };
                        menu = menu.item(item(
                            if table {
                                "分析表…"
                            } else {
                                "分析数据库…"
                            },
                            format!("ANALYZE{scope}"),
                            true,
                        ));
                        let options = [
                            ("常规…", ""),
                            ("完全…", " FULL"),
                            ("分析…", " ANALYZE"),
                            ("完全及分析…", " FULL ANALYZE"),
                        ]
                        .map(|(label, option)| (label, format!("VACUUM{option}{scope}")));
                        let subitem = make_item();
                        menu = menu.submenu(
                            if table {
                                "真空表"
                            } else {
                                "真空数据库"
                            },
                            window,
                            cx,
                            move |mut m, _, _| {
                                for (level, sql) in &options {
                                    m = m.item(subitem(level, sql.clone(), true))
                                }
                                m
                            },
                        );
                        menu = menu.item(if table {
                            item("重建表索引…", format!("REINDEX TABLE {qualified}"), true)
                        } else {
                            item(
                                "重建数据库索引…",
                                format!(
                                    "REINDEX DATABASE {}",
                                    quote_identifier(kind, &target.table.database)
                                ),
                                true,
                            )
                        });
                    }
                    DriverKind::Sqlite => {
                        if table {
                            menu = menu
                                .item(item("分析表…", format!("ANALYZE {name}"), true))
                                .item(item(
                                    "检查表…",
                                    format!("PRAGMA integrity_check({name})"),
                                    false,
                                ))
                                .item(item("重建表索引…", format!("REINDEX {name}"), true));
                        } else {
                            menu = menu
                                .item(item("分析数据库…", "ANALYZE".into(), true))
                                .item(item("真空数据库…", "VACUUM".into(), true))
                                .item(item("重建数据库索引…", "REINDEX".into(), true));
                        }
                    }
                    DriverKind::Mongodb => {
                        let choices = [("常规…", false), ("完整…", true)].map(|(label, full)| {
                            (
                                label,
                                serde_json::json!({"validate": target.table.name,"full":full})
                                    .to_string(),
                                false,
                            )
                        });
                        let subitem = make_item();
                        menu = menu.submenu("验证集合", window, cx, move |mut m, _, _| {
                            for (level, sql, changes) in &choices {
                                m = m.item(subitem(level, sql.clone(), *changes))
                            }
                            m
                        });
                    }
                    _ => {}
                }
                menu
            },
        )
    }

    fn maintenance_ready(&self, wb: &Workbench, changes: bool, cx: &App) -> bool {
        self.connection(wb).is_some_and(|c| {
            let db = &self.table.database;
            let table = !self.table.name.is_empty();
            c.catalog_scope_ready((!db.is_empty()).then_some(db.as_str()))
                && c.can_manage(cx)
                && (!table
                    || Node::find(&c.browse.nodes, &Object::Table(self.table.clone())).is_some())
                && (!changes
                    || (self.can_change(c)
                        && !(c.profile.config.kind() == DriverKind::Dameng && db == "SYS")))
        })
    }
}

impl Workbench {
    fn confirm_maintenance(
        &mut self,
        target: TableTarget,
        label: &'static str,
        command: String,
        changes: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !target.maintenance_ready(self, changes, cx) {
            return;
        }
        let connection = target.connection(self).unwrap();
        let scope = format!(
            "{}　{}　{}",
            connection.profile.name, target.table.database, target.table.name
        );
        let answer = dialogs::confirm(
            label,
            format!("{scope}\n{command}"),
            Some("取消"),
            "执行",
            w,
            cx,
        );
        cx.spawn_in(w, async move |view, cx| {
            if !answer.await.unwrap_or(false) {
                return;
            }
            let started = view.update(cx, |wb, cx| -> anyhow::Result<_> {
                anyhow::ensure!(
                    target.maintenance_ready(wb, changes, cx),
                    "目标状态已改变，请重新选择"
                );
                let c = target.connection(wb).context("连接已关闭")?;
                let config = queries::query_config(&c.profile.config, &target.table.database)?;
                let session = Session::connect(config, c.password.clone())?;
                let i = wb.database.connection_index(&target.connection).unwrap();
                wb.database.connections[i].browse.changing_table = Some(target.table.clone());
                wb.status = format!("正在执行 {label}");
                wb.status_error = false;
                cx.notify();
                Ok(session)
            });
            let Ok(started) = started else { return };
            let acquired = started.is_ok();
            let result = async {
                let (session, ready) = started?;
                ready.await.context("维护连接退出")??;
                let result = session
                    .execute(command)?
                    .await
                    .context("连接中断，请核对执行结果")?;
                if let Some(error) = result.error {
                    anyhow::bail!("{error}")
                }
                Ok::<_, anyhow::Error>(
                    result
                        .results
                        .iter()
                        .filter(|r| !r.columns.is_empty())
                        .map(ResultSet::tsv)
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            }
            .await;
            let _ = view.update_in(cx, |wb, w, cx| {
                let Some(i) = wb.database.connection_index(&target.connection) else {
                    return;
                };
                if wb.database.connections[i].generation != target.generation {
                    return;
                }
                if acquired {
                    wb.database.connections[i].browse.changing_table = None
                }
                let (heading, detail) = match result {
                    Ok(data) => (format!("{label} · 执行结果"), data),
                    Err(e) => (format!("{label} · 执行失败"), format!("{e:#}")),
                };
                wb.status_error = heading.ends_with("失败");
                wb.status = heading.clone();
                let _answer = dialogs::confirm(
                    heading,
                    if detail.is_empty() {
                        "执行完成".into()
                    } else {
                        detail
                    },
                    None,
                    "关闭",
                    w,
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }
}
