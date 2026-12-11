use super::*;
use devkit::database::catalog::mongo;
use gpui_kit::component::checkbox::Checkbox;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TransferFormat {
    Sql(Format),
    Mongo(mongo::Format),
}

impl TransferFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Sql(format) => format.extension(),
            Self::Mongo(format) => format.extension(),
        }
    }

    fn presentation(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Sql(Format::Csv) => ("pg-transfer-csv", "CSV", "逗号分隔 · .csv"),
            Self::Sql(Format::Tsv) => ("pg-transfer-tsv", "TSV", "制表符分隔 · .tsv"),
            Self::Sql(Format::Xlsx) => ("pg-transfer-xlsx", "Excel", "工作簿 · .xlsx"),
            Self::Mongo(mongo::Format::Csv) => ("mongo-transfer-csv", "CSV", "逗号分隔 · .csv"),
            Self::Mongo(mongo::Format::Json) => ("mongo-transfer-json", "JSON", "文档 · .json"),
        }
    }

    fn delimiter(self) -> Option<u8> {
        match self {
            Self::Sql(Format::Csv) | Self::Mongo(mongo::Format::Csv) => Some(b','),
            Self::Sql(Format::Tsv) => Some(b'\t'),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Format,
    File,
    Review,
    Running,
    Finished,
}

pub(in crate::ui::database::browser) struct TransferWizard {
    owner: WeakEntity<Workbench>,
    target: TableTarget,
    source: String,
    direction: Direction,
    kind: DriverKind,
    dark: bool,
    step: Step,
    format: TransferFormat,
    path: Option<PathBuf>,
    page: Option<ResultSet>,
    current_page: bool,
    headings: bool,
    waiting: bool,
    headers: Vec<String>,
    target_fields: Option<Vec<String>>,
    sqlite_source: Option<PathBuf>,
    feedback: Option<(bool, String)>,
}

impl TransferWizard {
    fn choices(&self) -> &'static [TransferFormat] {
        use TransferFormat::{Mongo, Sql};
        if self.current_page {
            &[Sql(Format::Csv), Sql(Format::Tsv)]
        } else if self.kind == DriverKind::Mongodb {
            &[Mongo(mongo::Format::Json), Mongo(mongo::Format::Csv)]
        } else {
            &[Sql(Format::Csv), Sql(Format::Tsv), Sql(Format::Xlsx)]
        }
    }

    fn has_all_rows(&self) -> bool {
        matches!(
            self.kind,
            DriverKind::Mysql
                | DriverKind::Postgres
                | DriverKind::Oracle
                | DriverKind::Dameng
                | DriverKind::Sqlite
                | DriverKind::Mongodb
        )
    }

    fn choose_scope(&mut self, current: bool) {
        if self.current_page != current {
            self.current_page = current;
            self.format = self.choices()[0];
            self.path = None;
        }
    }

    fn pick_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = if self.direction == Direction::Import {
            dialogs::open_file("选择导入文件", cx)
        } else {
            let name = self
                .target
                .table
                .name
                .replace(['/', '\\', ':', '?', '*', '"', '<', '>', '|'], "_");
            dialogs::save_file(&format!("{name}.{}", self.format.extension()), cx)
        };
        self.waiting = true;
        self.feedback = None;
        cx.spawn_in(window, async move |view, cx| {
            let result = prompt.await;
            let _ = view.update_in(cx, |wizard, _, cx| {
                wizard.waiting = false;
                match result {
                    Ok(Some(path)) => wizard.path = Some(path),
                    Ok(None) => {}
                    Err(error) => wizard.feedback = Some((true, format!("{error:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if self.direction == Direction::Export
            && let Some(source) = &self.sqlite_source
            && let (Ok(source), Ok(destination)) = (source.canonicalize(), path.canonicalize())
            && source == destination
        {
            self.feedback = Some((true, "请选择数据库文件以外的保存位置".into()));
            cx.notify();
            return;
        }
        self.feedback = None;
        self.headers.clear();
        if let (Direction::Import, Some(delimiter)) = (self.direction, self.format.delimiter()) {
            self.waiting = true;
            cx.spawn_in(window, async move |view, cx| {
                let headers = cx
                    .background_spawn(async move {
                        let mut reader = csv::ReaderBuilder::new()
                            .delimiter(delimiter)
                            .from_path(path)
                            .context("无法读取源文件")?;
                        let fields = reader.headers().context("无法读取列名")?;
                        anyhow::ensure!(!fields.is_empty(), "文件首行须为列名");
                        Ok::<_, anyhow::Error>(fields.iter().map(str::to_owned).collect::<Vec<_>>())
                    })
                    .await;
                let _ = view.update_in(cx, |wizard, _, cx| {
                    wizard.waiting = false;
                    match headers {
                        Ok(headers) => {
                            wizard.headers = headers;
                            wizard.step = Step::Review;
                        }
                        Err(error) => wizard.feedback = Some((true, format!("{error:#}"))),
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.step = Step::Review;
        }
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Review {
            return;
        }
        let Some(path) = self.path.clone() else {
            return;
        };
        let wizard = cx.entity().downgrade();
        self.step = Step::Running;
        self.feedback = None;
        if self.current_page {
            let Some(data) = self.page.take() else { return };
            let delimiter = self.format.delimiter().expect("当前页导出使用分隔文本");
            let headings = self.headings;
            cx.spawn_in(window, async move |view, cx| {
                let count = data.rows.len();
                let result = cx
                    .background_spawn(
                        async move { write_current_page(path, data, delimiter, headings) },
                    )
                    .await;
                let (error, message) = match result {
                    Ok(()) => (false, format!("已导出当前页的 {count} 行")),
                    Err(error) => (true, format!("导出失败 · {error:#}")),
                };
                let _ = view.update_in(cx, |wizard, _, cx| wizard.finish(error, message, cx));
            })
            .detach();
        } else {
            let result = self
                .owner
                .update(cx, |owner, cx| {
                    owner.start_wizard_transfer(
                        self.target.clone(),
                        self.direction,
                        self.format,
                        path,
                        wizard,
                        window,
                        cx,
                    )
                })
                .context("数据库工作区已关闭")
                .and_then(|result| result);
            if let Err(error) = result {
                self.finish(true, format!("{error:#}"), cx);
            }
        }
        cx.notify();
    }

    fn finish(&mut self, error: bool, message: String, cx: &mut Context<Self>) {
        self.feedback = Some((error, message));
        self.step = Step::Finished;
        cx.notify();
    }
}

impl Render for TransferWizard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::new(self.dark);
        let import = self.direction == Direction::Import;
        let title = match (import, self.step) {
            (_, Step::Format) => "选择文件格式",
            (true, Step::File) => "选择来源文件",
            (false, Step::File) => "选择保存位置",
            (true, Step::Review) => "核对导入设置",
            (false, Step::Review) => "核对导出设置",
            (true, Step::Running) => "正在导入数据…",
            (false, Step::Running) => "正在导出数据…",
            (_, Step::Finished) => "执行结果",
        };
        let step_index = match self.step {
            Step::Format => 0,
            Step::File => 1,
            Step::Review => 2,
            Step::Running | Step::Finished => 3,
        };
        let mut body = div().flex().flex_col().gap_3().min_h(px(205.));
        match self.step {
            Step::Format => {
                if !import && self.page.is_some() {
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(palette.muted)
                                    .child(tr("记录范围")),
                            )
                            .when(self.has_all_rows(), |row| {
                                row.child(
                                    Button::new("transfer-scope-all")
                                        .small()
                                        .label(tr("全部记录"))
                                        .when(!self.current_page, |button| button.primary())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.choose_scope(false);
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new("transfer-scope-page")
                                    .small()
                                    .label(format!(
                                        "当前页 · {} 行",
                                        self.page.as_ref().map_or(0, |data| data.rows.len())
                                    ))
                                    .when(self.current_page, |button| button.primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.choose_scope(true);
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                for &choice in self.choices() {
                    let (id, label, detail) = choice.presentation();
                    let selected = self.format == choice;
                    body = body.child(
                        div()
                            .id(id)
                            .test_support()
                            .cursor_pointer()
                            .flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .rounded_md()
                            .border_1()
                            .border_color(if selected {
                                palette.accent
                            } else {
                                palette.border
                            })
                            .px_3()
                            .py_2()
                            .hover(|el| el.bg(palette.soft))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.format != choice {
                                    this.format = choice;
                                    this.path = None;
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(ui_px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(palette.muted)
                                    .child(detail),
                            )
                            .child(div().w(px(16.)).when(selected, |el| {
                                el.child(
                                    Icon::new(assets::IconName::Check)
                                        .size(px(15.))
                                        .text_color(palette.accent),
                                )
                            })),
                    );
                }
            }
            Step::File => {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .border_1()
                                .border_color(palette.border)
                                .rounded_md()
                                .px_2()
                                .py_2()
                                .text_size(ui_px(12.))
                                .text_ellipsis()
                                .text_color(if self.path.is_some() {
                                    palette.text
                                } else {
                                    palette.muted
                                })
                                .child(self.path.as_ref().map_or_else(
                                    || {
                                        if import {
                                            "尚未选择源文件".into()
                                        } else {
                                            "尚未选择保存位置".into()
                                        }
                                    },
                                    |path| path.display().to_string(),
                                )),
                        )
                        .child(
                            Button::new("transfer-browse")
                                .small()
                                .label(tr("浏览…"))
                                .disabled(self.waiting)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.pick_path(window, cx)),
                                ),
                        ),
                );
            }
            Step::Review => {
                body = body
                    .child(
                        div()
                            .rounded_md()
                            .border_1()
                            .border_color(palette.border)
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(palette.muted)
                                    .child(if import { "源文件" } else { "输出文件" }),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(13.))
                                    .text_ellipsis()
                                    .child(self.path.as_ref().unwrap().display().to_string()),
                            )
                            .child(div().text_size(ui_px(12.)).text_color(palette.muted).child(
                                match (import, self.kind, self.current_page) {
                                    (true, DriverKind::Mongodb, _) => {
                                        "追加文档。遇到重复键或服务端错误时，已写入的文档会保留。"
                                    }
                                    (true, _, _) => {
                                        "按列名匹配并追加数据。已有记录会保留，失败时整批回滚。"
                                    }
                                    (false, _, true) => "导出当前页的记录与可见列。",
                                    _ => "导出目标对象中的全部记录。",
                                },
                            )),
                    )
                    .when(!self.headers.is_empty(), |body| {
                        let has_target = self.target_fields.is_some();
                        let heading = div()
                            .flex()
                            .px_2()
                            .py_1()
                            .bg(palette.soft)
                            .text_color(palette.muted)
                            .text_size(ui_px(12.))
                            .child(div().flex_1().child(tr("源文件字段")))
                            .when(has_target, |header| {
                                header.child(div().flex_1().child(tr("目标字段")))
                            });
                        body.child(
                            div()
                                .rounded_md()
                                .border_1()
                                .border_color(palette.border)
                                .overflow_hidden()
                                .child(heading)
                                .child(
                                    div()
                                        .id("transfer-field-preview")
                                        .max_h(px(110.))
                                        .overflow_y_scroll()
                                        .children(self.headers.iter().map(|field| {
                                            let target =
                                                self.target_fields.as_ref().map(|fields| {
                                                    if fields.contains(field) {
                                                        field.clone()
                                                    } else {
                                                        "没有同名可写字段".into()
                                                    }
                                                });
                                            div()
                                                .flex()
                                                .px_2()
                                                .py_1()
                                                .text_size(ui_px(12.))
                                                .border_t_1()
                                                .border_color(palette.border)
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .text_ellipsis()
                                                        .child(field.clone()),
                                                )
                                                .when_some(target, |row, target| {
                                                    row.child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_ellipsis()
                                                            .child(target),
                                                    )
                                                })
                                        })),
                                ),
                        )
                    })
                    .when(self.current_page, |body| {
                        body.child(
                            Checkbox::new("transfer-headings")
                                .label(tr("包含列标题"))
                                .checked(self.headings)
                                .on_click(cx.listener(|this, checked, _, cx| {
                                    this.headings = *checked;
                                    cx.notify();
                                })),
                        )
                    });
            }
            Step::Running | Step::Finished => {}
        }
        if let Some((error, message)) = &self.feedback {
            body = body.child(
                div()
                    .rounded_md()
                    .border_1()
                    .border_color(palette.border)
                    .p_3()
                    .text_size(ui_px(13.))
                    .text_color(if *error {
                        rgb(0xd77382).into()
                    } else {
                        palette.text
                    })
                    .child(message.clone()),
            );
        }
        let mut footer = dialogs::footer(cx);
        if matches!(self.step, Step::File | Step::Review) {
            footer = footer.child(
                dialogs::button("transfer-back")
                    .label(tr("上一步"))
                    .disabled(self.waiting)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step = if this.step == Step::Review {
                            Step::File
                        } else {
                            Step::Format
                        };
                        this.feedback = None;
                        cx.notify();
                    })),
            );
        }
        if self.step != Step::Running {
            footer = footer.child(
                dialogs::button("transfer-close")
                    .when(self.step == Step::Finished, |button| button.primary())
                    .when(self.step != Step::Finished, |button| button.ghost())
                    .label(if self.step == Step::Finished {
                        "关闭"
                    } else {
                        "取消"
                    })
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            );
        }
        if matches!(self.step, Step::Format | Step::File) {
            footer = footer.child(
                dialogs::button("transfer-next")
                    .primary()
                    .label(tr("下一步"))
                    .disabled(self.waiting || (self.step == Step::File && self.path.is_none()))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.step == Step::Format {
                            this.step = Step::File;
                            cx.notify();
                        } else {
                            this.review(window, cx);
                        }
                    })),
            );
        } else if self.step == Step::Review {
            footer = footer.child(
                dialogs::button("transfer-start")
                    .primary()
                    .label(if import {
                        "开始导入"
                    } else {
                        "开始导出"
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
            );
        }
        let body = dialogs::body()
            .child(
                div().flex().items_center().gap_4().children(
                    ["格式", "文件", "核对", "结果"]
                        .into_iter()
                        .enumerate()
                        .map(|(i, label)| {
                            div()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .text_size(ui_px(12.))
                                .text_color(palette.muted)
                                .when(i == step_index, |step| {
                                    step.bg(palette.tint)
                                        .text_color(palette.accent)
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .child(tr(label))
                        }),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(ui_px(12.))
                            .text_color(palette.muted)
                            .text_ellipsis()
                            .child(self.source.clone()),
                    ),
            )
            .child(body);
        div()
            .id("table-transfer-wizard")
            .test_support()
            .w_full()
            .flex()
            .flex_col()
            .child(body)
            .when(self.step != Step::Running, |wizard| wizard.child(footer))
    }
}

impl Workbench {
    pub(super) fn open_transfer_wizard(
        &mut self,
        target: TableTarget,
        direction: Direction,
        kind: DriverKind,
        page: Option<ResultSet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = target.connection(self) else {
            return;
        };
        let source = format!("{} · {}", connection.profile.name, target.table.label());
        let sqlite_source = match &connection.profile.config {
            ConnectionConfig::Sqlite(config) => Some(config.path.clone()),
            _ => None,
        };
        let target_fields = (direction == Direction::Import && kind.language() == "sql")
            .then(|| {
                connection
                    .browse
                    .tables
                    .iter()
                    .find(|table| table.object == target.table)
            })
            .flatten()
            .and_then(|table| table.draft.as_ref())
            .map(|draft| {
                draft
                    .metadata
                    .columns
                    .iter()
                    .filter(|column| !column.generated)
                    .map(|column| column.name.clone())
                    .collect()
            });
        let current_page = !matches!(
            kind,
            DriverKind::Mysql
                | DriverKind::Postgres
                | DriverKind::Oracle
                | DriverKind::Dameng
                | DriverKind::Sqlite
                | DriverKind::Mongodb
        );
        let owner = cx.entity().downgrade();
        let dark = self.workspace.dark;
        let state = cx.new(|_| TransferWizard {
            owner,
            target,
            source,
            direction,
            kind,
            dark,
            step: Step::Format,
            format: if kind == DriverKind::Mongodb {
                TransferFormat::Mongo(mongo::Format::Json)
            } else {
                TransferFormat::Sql(Format::Csv)
            },
            path: None,
            page,
            current_page,
            headings: true,
            waiting: false,
            headers: Vec::new(),
            target_fields,
            sqlite_source,
            feedback: None,
        });
        let title = if direction == Direction::Import {
            "导入向导"
        } else {
            "导出向导"
        };
        dialogs::open(window, cx, 640., tr(title), move |dialog, _, _| {
            dialog.child(state.clone())
        });
    }
}

pub(in crate::ui::database::browser) fn wizard_finished(
    wizard: Option<&WeakEntity<TransferWizard>>,
    error: bool,
    message: &str,
    cx: &mut App,
) {
    if let Some(wizard) = wizard {
        let _ = wizard.update(cx, |wizard, cx| wizard.finish(error, message.into(), cx));
    }
}

fn write_current_page(
    path: PathBuf,
    data: ResultSet,
    delimiter: u8,
    headings: bool,
) -> anyhow::Result<()> {
    let parent = path.parent().context("缺少目标目录")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut csv = csv::WriterBuilder::new()
            .delimiter(delimiter)
            .terminator(csv::Terminator::CRLF)
            .from_writer(file.as_file_mut());
        if headings {
            csv.write_record(&data.columns)?;
        }
        for row in &data.rows {
            csv.write_record(row.iter().map(Cell::text))?;
        }
        csv.flush()?;
    }
    file.persist(path).context("无法保存导出文件")?;
    Ok(())
}
