use super::*;

impl TransferWindow {
    pub(super) fn run(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        ensure!(!self.busy() && self.step == Step::Confirm, "传输状态已变化");
        self.validate_location(cx)?;
        let tables = self.mappings(cx);
        core_transfer::check_names(self.kind(), &tables)?;
        let count = tables.iter().filter(|m| m.action != Action::Skip).count();
        let mut locked = vec![];
        let task = self.owner.update(cx, |wb, cx| -> Result<_> {
            let db = &mut wb.database;
            let source = self.sides[0].scope.endpoint(db)?;
            let destination = if self.file_mode {
                Destination::File(self.path.clone().context("请选择 SQL 文件")?, self.encoding)
            } else {
                Destination::Database(self.sides[1].scope.endpoint(db)?)
            };
            for (i, side) in self
                .sides
                .iter()
                .enumerate()
                .take(if self.file_mode { 1 } else { 2 })
            {
                let c = side.scope.connection(db)?;
                ensure!(
                    !c.browse.operations.submitting(),
                    "该连接有其他写操作，请稍后重试"
                );
                let mut scope = TableRef {
                    database: side.scope.database.clone(),
                    schema: side.scope.schema.clone(),
                    name: String::new(),
                };
                for m in tables.iter().filter(|m| m.action != Action::Skip) {
                    scope.name = if i == 0 {
                        m.source.clone()
                    } else {
                        m.target.clone()
                    };
                    ensure!(
                        c.browse.can_change_table(&scope, false),
                        "请先完成相关表的操作并提交或撤销暂存修改"
                    );
                    if i == 1 && m.action == Action::Replace {
                        ensure!(
                            !c.browse.tabs.tables.iter().any(|t| t.object == scope),
                            "请先关闭要重建的目标表页签"
                        );
                    }
                }
                scope.name.clear();
                locked.push(TableTarget::new(c, &scope));
            }
            for lock in &locked {
                let idx = db.connection_index(&lock.connection).unwrap();
                db.connections[idx].browse.operations.changing_table = Some(lock.table.clone());
            }
            cx.notify();
            Ok(Transfer {
                source,
                destination,
                tables,
                options: self.options,
            })
        })??;
        self.status = task
            .tables
            .iter()
            .map(|m| {
                if m.action == Action::Skip {
                    "已跳过"
                } else {
                    "等待中"
                }
                .into()
            })
            .collect();
        self.step = Step::Running;
        self.dirty = false;
        self.cancel = Arc::new(false.into());
        let cancel = self.cancel.clone();
        let owner = self.owner.clone();
        let workbench = self.workbench;
        self.summary = "正在读取源表…".into();
        cx.spawn_in(w, async move |view, cx| {
            let (tx, mut rx) = futures::channel::mpsc::unbounded();
            let job = cx.background_spawn(async move {
                task.run(&cancel, |p| {
                    if tx.unbounded_send(p).is_err() {
                        cancel.store(true, Ordering::Relaxed)
                    }
                })
            });
            let mut complete = 0;
            let mut rows_total = 0;
            while let Some(event) = rx.next().await {
                let _ = view.update(cx, |s, cx| {
                    match event {
                        Progress::Reading(i) => s.status[i] = "读取中".into(),
                        Progress::Writing(i, n) => {
                            s.summary = format!("正在写入 · {complete} / {count} 张表");
                            s.status[i] = format!("写入中 · {n} 行");
                        }
                        Progress::Written(i, n) => {
                            complete += 1;
                            rows_total += n;
                            s.status[i] = format!("待确认 · {n} 行");
                        }
                        Progress::Failed(i) => s.status[i] = "失败".into(),
                    }
                    cx.notify()
                });
            }
            let result = job.await;
            let _ = cx.update_window(workbench, |_, window, cx| {
                let _ = owner.update(cx, |wb, cx| {
                    for (i, lock) in locked.iter().enumerate() {
                        let Some(idx) = wb.database.connection_index(&lock.connection) else {
                            continue;
                        };
                        let c = &mut wb.database.connections[idx];
                        if c.generation != lock.generation {
                            continue;
                        }
                        if c.browse.operations.changing_table.as_ref() == Some(&lock.table) {
                            c.browse.operations.changing_table = None;
                        }
                        if i == 1 && c.main.connected {
                            let scope = if let Some(schema) = &lock.table.schema {
                                Object::Schema {
                                    database: lock.table.database.clone(),
                                    name: schema.clone(),
                                }
                            } else {
                                Object::Database(lock.table.database.clone())
                            };
                            if c.browse.catalog.find(&scope).is_some_and(|n| n.loaded) {
                                wb.database_actions().refresh_catalog(
                                    idx,
                                    Some(&scope),
                                    window,
                                    cx,
                                );
                            }
                        }
                    }
                    cx.notify();
                });
            });
            let _ = view.update(cx, |s, cx| {
                s.step = Step::Finished;
                let ok = result.is_ok();
                for status in &mut s.status {
                    if status.starts_with("待确认") {
                        *status = if ok {
                            status.replace("待确认", "已完成")
                        } else {
                            "请核对结果".into()
                        }
                    } else if !matches!(status.as_str(), "失败" | "已跳过") {
                        *status = "未完成".into()
                    }
                }
                let stopped = s.cancel.load(Ordering::Relaxed);
                s.summary = if ok {
                    format!("传输完成 · {complete} 张表 · {rows_total} 行")
                } else if stopped {
                    "传输已停止，请核对目标状态".into()
                } else {
                    "传输未全部完成".into()
                };
                s.error = result.err().map(|e| e.to_string());
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}
