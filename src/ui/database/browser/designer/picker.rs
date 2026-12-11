use super::*;
use devkit::database::catalog::{
    design::{IndexKey, column_identifier, column_terms},
    quote_identifier,
};
use gpui_kit::component::WindowExt;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PickKind {
    IndexFields,
    ForeignFields,
    TriggerFields,
    Schema,
    Table,
    ReferenceFields,
}
impl PickKind {
    pub(super) fn from_cell(cell: CellKind) -> Option<Self> {
        use ItemCell::*;
        match cell {
            CellKind::Object(ItemGroup::Index | ItemGroup::Unique, Definition) => {
                Some(Self::IndexFields)
            }
            CellKind::Object(ItemGroup::ForeignKey, Qualifier) => Some(Self::ForeignFields),
            CellKind::Object(ItemGroup::Trigger, TriggerFields) => Some(Self::TriggerFields),
            CellKind::Object(ItemGroup::ForeignKey, Schema) => Some(Self::Schema),
            CellKind::Object(ItemGroup::ForeignKey, Table) => Some(Self::Table),
            CellKind::Object(ItemGroup::ForeignKey, Definition) => Some(Self::ReferenceFields),
            _ => None,
        }
    }
    fn multiple(self) -> bool {
        !matches!(self, Self::Schema | Self::Table)
    }
    fn title(self) -> &'static str {
        match self {
            Self::IndexFields => "选择索引字段",
            Self::ForeignFields => "选择外键字段",
            Self::TriggerFields => "选择更新时触发的字段",
            Self::Schema => "选择被引用的模式",
            Self::Table => "选择被引用的表",
            Self::ReferenceFields => "选择被引用的字段",
        }
    }
}

struct Choice {
    label: String,
    value: String,
    key: Option<IndexKey>,
}
struct Choices {
    items: Vec<Choice>,
    available: usize,
    selected: Vec<usize>,
}
impl Choices {
    fn new(
        names: Vec<String>,
        pick: PickKind,
        current: &str,
        driver: DriverKind,
    ) -> anyhow::Result<Self> {
        let mut items: Vec<_> = names
            .into_iter()
            .map(|label| {
                let value = if pick.multiple() {
                    quote_identifier(driver, &label)
                } else {
                    label.clone()
                };
                let key = (pick == PickKind::IndexFields)
                    .then(|| IndexKey::parse(&value, driver))
                    .transpose()?;
                Ok(Choice { label, value, key })
            })
            .collect::<anyhow::Result<_>>()?;
        let available = items.len();
        let mut selected = vec![];
        if pick.multiple() {
            for term in column_terms(current, driver)? {
                let key = (pick == PickKind::IndexFields)
                    .then(|| IndexKey::parse(term, driver))
                    .transpose()?;
                let name = match &key {
                    Some(key) => key.column(driver),
                    None => column_identifier(term, driver),
                };
                let index = name.as_deref().and_then(|name| {
                    items[..available].iter().position(|c| {
                        c.label == name
                            || (matches!(driver, DriverKind::Mysql | DriverKind::Sqlite)
                                && c.label.eq_ignore_ascii_case(name))
                    })
                });
                if let Some(i) = index.filter(|i| !selected.contains(i)) {
                    items[i].value = term.to_owned();
                    items[i].key = key;
                    selected.push(i);
                } else if let Some(key) = key
                    && (index.is_some() || name.is_none())
                {
                    // An expression or another occurrence of the same column has its own options.
                    selected.push(items.len());
                    items.push(Choice {
                        label: name.unwrap_or_else(|| key.operand().into()),
                        value: term.into(),
                        key: Some(key),
                    });
                }
            }
        } else if let Some(i) = items.iter().position(|c| c.value == current) {
            selected.push(i);
        }
        Ok(Self {
            items,
            available,
            selected,
        })
    }
    fn value(&self, current: &str, pick: PickKind, driver: DriverKind) -> String {
        let values: Vec<_> = self
            .selected
            .iter()
            .map(|&i| {
                let item = &self.items[i];
                item.key
                    .as_ref()
                    .map_or_else(|| item.value.clone(), IndexKey::sql)
            })
            .collect();
        if pick.multiple() && column_terms(current, driver).is_ok_and(|old| old == values) {
            current.to_owned()
        } else {
            values.join(", ")
        }
    }
}

enum Source {
    Local(Vec<String>),
    Catalog(BrowseRequest),
}
struct DesignPicker {
    pick: PickKind,
    driver: DriverKind,
    current: String,
    choices: Option<anyhow::Result<Choices>>,
    load_task: Option<Task<()>>,
    cell: CellKind,
    row: usize,
    schema: String,
    workbench: WeakEntity<Workbench>,
    allow_order: bool,
    prefix_limits: BTreeMap<String, Option<u32>>,
    prefix_inputs: BTreeMap<usize, Entity<InputState>>,
    sqlite_keys: Option<Entity<InputState>>,
    validation: Option<String>,
}

impl Workbench {
    pub(super) fn open_design_picker(
        &mut self,
        index: usize,
        row: usize,
        cell: CellKind,
        pick: PickKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let c = &self.database.connections[index];
        let (table, sheet) = match c.browse.page {
            DatabasePage::NewTable(k) => {
                let d = &c.browse.designs[&k];
                (d.table(cx), &d.sheet)
            }
            DatabasePage::Table(i) => {
                let p = &c.browse.tables[i];
                let Some(sheet) = &p.designer else { return };
                (p.object.clone(), sheet)
            }
            _ => return,
        };
        let driver = c.profile.config.kind();
        let current = cell.value(&sheet.draft, row).to_owned();
        let fk = sheet.draft.objects.items(ItemGroup::ForeignKey).get(row);
        let home = table.schema.as_ref().unwrap_or(&table.database);
        let schema = fk
            .map(|f| &f.referenced_schema)
            .filter(|s| !s.is_empty())
            .unwrap_or(home)
            .clone();
        let ref_table = fk.map_or("", |f| f.referenced_table.as_str());
        let local = || {
            Source::Local(
                sheet
                    .draft
                    .fields
                    .iter()
                    .filter(|f| !f.name.trim().is_empty())
                    .map(|f| f.name.clone())
                    .collect(),
            )
        };
        let scoped = matches!(driver, DriverKind::Postgres | DriverKind::Oracle);
        let ref_database = if scoped {
            table.database.clone()
        } else {
            schema.clone()
        };
        let source = match pick {
            PickKind::IndexFields | PickKind::ForeignFields | PickKind::TriggerFields => {
                Ok(local())
            }
            PickKind::Schema => Ok(Source::Catalog(if scoped || driver == DriverKind::Mysql {
                BrowseRequest::Namespaces {
                    database: scoped.then(|| table.database.clone()),
                }
            } else {
                BrowseRequest::Databases
            })),
            PickKind::Table => Ok(Source::Catalog(BrowseRequest::Tables {
                database: ref_database,
                schema: scoped.then(|| schema.clone()),
            })),
            PickKind::ReferenceFields if ref_table.is_empty() => {
                Err(anyhow::anyhow!("请先选择被引用的表"))
            }
            PickKind::ReferenceFields
                if &schema == home
                    && (ref_table == table.name
                        || (driver == DriverKind::Sqlite
                            && ref_table.eq_ignore_ascii_case(&table.name))) =>
            {
                Ok(local())
            }
            PickKind::ReferenceFields => Ok(Source::Catalog(BrowseRequest::ColumnNames {
                table: TableRef {
                    database: ref_database,
                    schema: scoped.then(|| schema.clone()),
                    name: ref_table.into(),
                },
            })),
        };
        let include_self =
            (pick == PickKind::Table && &schema == home && !table.name.trim().is_empty())
                .then_some(table.name);
        let index_item = match cell {
            CellKind::Object(group @ (ItemGroup::Index | ItemGroup::Unique), _) => {
                sheet.draft.objects.items(group).get(row)
            }
            _ => None,
        };
        let order_supported = match object_editor::server_version(&c.description) {
            Some(("MySQL", version)) => {
                version.0 >= 8
                    && (sheet.draft.objects.options.engine.is_empty()
                        || sheet
                            .draft
                            .objects
                            .options
                            .engine
                            .eq_ignore_ascii_case("innodb"))
            }
            Some(("MariaDB", version)) => version >= (10, 8, 0),
            _ => true,
        };
        let prefix_limits = if pick == PickKind::IndexFields
            && driver == DriverKind::Mysql
            && index_item.is_none_or(DesignItem::supports_index_prefix)
        {
            sheet
                .draft
                .fields
                .iter()
                .filter(|f| f.supports_index_prefix())
                .map(|f| (f.name.clone(), f.length.parse().ok()))
                .collect()
        } else {
            BTreeMap::new()
        };
        let workbench = cx.entity().downgrade();
        let picker = cx.new(|cx| {
            let mut picker = DesignPicker {
                pick,
                driver,
                current,
                choices: None,
                load_task: None,
                cell,
                row,
                schema,
                workbench,
                allow_order: order_supported
                    && index_item.is_none_or(DesignItem::supports_index_order),
                prefix_limits,
                prefix_inputs: BTreeMap::new(),
                sqlite_keys: None,
                validation: None,
            };
            if let Err(error) = source.and_then(|s| {
                picker.load_choices(
                    s,
                    c.browse.session.as_ref(),
                    include_self,
                    c.shows_system_objects(),
                    cx,
                )
            }) {
                picker.choices = Some(Err(error));
            }
            picker
        });
        let Some(s) = self.active_sheet() else { return };
        s.cell = None;
        s.picker_id = Some(picker.entity_id());
        if let CellKind::Object(group, _) = cell {
            s.item_selection[group as usize] = Some(row);
        }
        let width = match pick {
            PickKind::IndexFields => {
                if scoped {
                    610.
                } else {
                    710.
                }
            }
            p if p.multiple() => 520.,
            _ => dialogs::COMPACT,
        };
        dialogs::open(window, cx, width, pick.title(), move |dialog, _, _| {
            dialog.on_ok(|_, _, _| false).child(picker.clone())
        });
        cx.notify();
    }
}

impl DesignPicker {
    fn load_choices(
        &mut self,
        source: Source,
        session: Option<&Browser>,
        include_self: Option<String>,
        show_system: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let request = match source {
            Source::Local(names) => {
                self.choices = Some(Choices::new(names, self.pick, &self.current, self.driver));
                return Ok(());
            }
            Source::Catalog(request) => request,
        };
        let response = session.context("数据库浏览会话已关闭")?.load(request)?;
        self.load_task = Some(cx.spawn(async move |weak, cx| {
            let result = response
                .await
                .context("数据库浏览线程意外退出")
                .and_then(|reply| reply);
            let _ = weak.update(cx, |picker, cx| {
                picker.choices = Some(result.and_then(|reply| {
                    let mut names = match reply {
                        BrowseReply::Names(names) => names,
                        BrowseReply::Namespaces(schemas)
                        | BrowseReply::DamengSchemas { schemas, .. } => schemas
                            .into_iter()
                            .filter(|s| show_system || !s.system)
                            .map(|s| s.name)
                            .collect(),
                        BrowseReply::Tables(rows) => {
                            rows.into_iter().map(|r| r.table.name).collect()
                        }
                        _ => anyhow::bail!("数据库返回了意外的目录类型"),
                    };
                    if let Some(name) = include_self
                        && !names.contains(&name)
                    {
                        names.push(name);
                        names.sort();
                    }
                    Choices::new(names, picker.pick, &picker.current, picker.driver)
                }));
                cx.notify();
            });
        }));
        Ok(())
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.sqlite_keys {
            let value = input.read(cx).value().trim().to_owned();
            if let Err(error) = column_terms(&value, self.driver).and_then(|terms| {
                terms
                    .into_iter()
                    .try_for_each(|term| IndexKey::parse(term, self.driver).map(drop))
            }) {
                self.validation = Some(error.to_string());
                cx.notify();
                return;
            }
            self.apply_value(value, window, cx);
            return;
        }
        let Some(Ok(choices)) = &mut self.choices else {
            return;
        };
        for &i in &choices.selected {
            if let Some(input) = self.prefix_inputs.get(&i) {
                let text = input.read(cx).value();
                let label = &choices.items[i].label;
                let length = text.trim();
                let prefix = if length.is_empty() {
                    None
                } else {
                    let limit = self.prefix_limits.get(label).copied().flatten();
                    let parsed = length.parse::<u32>().ok().filter(|&n| {
                        n > 0
                            && length.bytes().all(|b| b.is_ascii_digit())
                            && limit.is_none_or(|max| n <= max)
                    });
                    if parsed.is_none() {
                        let range = limit.map_or_else(
                            || "正整数".to_string(),
                            |max| format!("1 至 {max} 之间的整数"),
                        );
                        self.validation =
                            Some(format!("“{label}”的前缀长度须为{range}，留空表示整列。"));
                        cx.notify();
                        return;
                    }
                    parsed
                };
                if let Some(key) = &mut choices.items[i].key {
                    key.options.prefix = prefix;
                }
            }
        }
        let value = choices.value(&self.current, self.pick, self.driver);
        self.apply_value(value, window, cx);
    }

    fn apply_value(&self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        let _ = self.workbench.update(cx, |view, cx| {
            let Some(s) = view.active_sheet().filter(|s| s.picker_id == Some(id)) else {
                return;
            };
            s.picker_id = None;
            if value == self.current {
                return;
            }
            self.cell.set(&mut s.draft, self.row, value.clone());
            if matches!(self.pick, PickKind::Table | PickKind::Schema) {
                let fk = &mut s.draft.objects.items_mut(ItemGroup::ForeignKey)[self.row];
                match self.pick {
                    PickKind::Schema if value != self.schema => {
                        fk.referenced_table.clear();
                        fk.definition.clear();
                    }
                    PickKind::Table => {
                        if self.driver != DriverKind::Sqlite {
                            fk.referenced_schema.clone_from(&self.schema);
                        }
                        fk.definition.clear();
                    }
                    _ => {}
                }
            }
            cx.notify();
        });
        window.close_dialog(cx);
    }
    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(Ok(c)) = &mut self.choices {
            self.validation = None;
            if c.selected.contains(&i) {
                c.selected.retain(|&v| v != i);
            } else {
                c.selected.push(i);
            }
            cx.notify();
        }
    }
    fn move_key(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if let Some(Ok(c)) = &mut self.choices
            && to < c.selected.len()
        {
            c.selected.swap(from, to);
            cx.notify();
        }
    }
}

impl Render for DesignPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.global::<Theme>().mode.is_dark());
        let mut root = dialogs::body();
        let multi = self.pick.multiple();
        let index = self.pick == PickKind::IndexFields;
        let mysql_prefix = index && self.driver == DriverKind::Mysql;
        let sqlite_index = self.driver == DriverKind::Sqlite
            && self.cell == CellKind::Object(ItemGroup::Index, ItemCell::Definition);
        match (&self.sqlite_keys, &self.choices) {
            (Some(input), _) => {
                root = root
                    .child(tr(
                        "输入以逗号分隔的索引字段或表达式，可包含 COLLATE 和排序方向。",
                    ))
                    .child(
                        div()
                            .id("sqlite-index-keys-input")
                            .test_support()
                            .child(Input::new(input).w_full()),
                    );
            }
            (None, None) => root = root.child(tr("正在读取数据库目录…")),
            (None, Some(Err(e))) => root = root.child(format!("{e:#}")),
            (None, Some(Ok(c))) => {
                if mysql_prefix {
                    for &i in &c.selected {
                        let item = &c.items[i];
                        if let Some(key) = &item.key
                            && key.column(self.driver).is_some()
                            && self.prefix_limits.contains_key(&item.label)
                        {
                            self.prefix_inputs.entry(i).or_insert_with(|| {
                                cx.new(|cx| {
                                    InputState::new(window, cx)
                                        .placeholder(tr("整列"))
                                        .default_value(
                                            key.options
                                                .prefix
                                                .map(|n| n.to_string())
                                                .unwrap_or_default(),
                                        )
                                })
                            });
                        }
                    }
                }
                let available = div()
                    .id("design-picker-choices")
                    .test_support()
                    .h(px(215.))
                    .overflow_y_scroll()
                    .children(c.items[..c.available].iter().enumerate().map(|(i, item)| {
                        let id = ("design-picker-option", i);
                        if multi {
                            div()
                                .h(px(28.))
                                .flex()
                                .items_center()
                                .child(
                                    Checkbox::new(id)
                                        .small()
                                        .label(item.label.clone())
                                        .checked(c.selected.contains(&i))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.toggle(i, cx)),
                                        ),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .id(id)
                                .test_support()
                                .aria_label(item.label.clone())
                                .h(px(28.))
                                .px_2()
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .hover(|d| d.bg(p.soft))
                                .when(c.selected.contains(&i), |d| d.bg(p.tint))
                                .child(item.label.clone())
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    if let Some(Ok(c)) = &mut this.choices {
                                        c.selected = vec![i];
                                    }
                                    this.apply(w, cx);
                                }))
                                .into_any_element()
                        }
                    }))
                    .when(c.available == 0, |d| d.child(tr("没有可选项")));
                let pane = |title: &'static str| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_color(p.muted).child(title))
                };
                if multi {
                    let ordered = div()
                        .id("design-picker-order")
                        .h(px(215.))
                        .overflow_y_scroll()
                        .children(c.selected.iter().enumerate().map(|(pos, &i)| {
                            div()
                                .flex()
                                .items_center()
                                .h(px(28.))
                                .gap_1()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_ellipsis()
                                        .child(c.items[i].label.clone()),
                                )
                                .when_some(c.items[i].key.as_ref(), |row, key| {
                                    let desc = key.options.descending;
                                    row.child(
                                        Button::new(("picker-sort", pos))
                                            .ghost()
                                            .small()
                                            .w(px(58.))
                                            .label(if desc { "降序" } else { "升序" })
                                            .tooltip(if self.allow_order {
                                                "切换升序或降序"
                                            } else {
                                                "当前索引类型或服务器不支持降序"
                                            })
                                            .disabled(!self.allow_order && !desc)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(Ok(c)) = &mut this.choices
                                                    && let Some(key) = &mut c.items[i].key
                                                {
                                                    key.options.descending =
                                                        !key.options.descending;
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                })
                                .when(mysql_prefix, |row| {
                                    let mut cell = div().w(px(72.)).flex_none();
                                    if let Some(input) = self.prefix_inputs.get(&i) {
                                        cell = cell.child(
                                            Input::new(input).id(("picker-prefix", pos)).small(),
                                        );
                                    } else {
                                        cell = cell.text_color(p.muted).child("—");
                                    }
                                    row.child(cell)
                                })
                                .child(
                                    Button::new(("picker-up", pos))
                                        .ghost()
                                        .xsmall()
                                        .icon(action_icon(assets::IconName::ArrowUp, pos > 0))
                                        .accessibility_label(tr("上移字段"))
                                        .tooltip(tr("上移"))
                                        .disabled(pos == 0)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.move_key(pos, pos.saturating_sub(1), cx)
                                        })),
                                )
                                .child(
                                    Button::new(("picker-down", pos))
                                        .ghost()
                                        .xsmall()
                                        .icon(action_icon(
                                            assets::IconName::ArrowDown,
                                            pos + 1 < c.selected.len(),
                                        ))
                                        .accessibility_label(tr("下移字段"))
                                        .tooltip(tr("下移"))
                                        .disabled(pos + 1 == c.selected.len())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.move_key(pos, pos + 1, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("picker-remove", pos))
                                        .ghost()
                                        .xsmall()
                                        .icon(action_icon(assets::IconName::X, true))
                                        .accessibility_label(tr("移除字段"))
                                        .tooltip(tr("移除"))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.toggle(i, cx)),
                                        ),
                                )
                        }));
                    root = root.child(
                        div()
                            .flex()
                            .gap_3()
                            .child(
                                pane("可选字段")
                                    .when(index, |pane| pane.flex_none().w(px(174.)))
                                    .child(available),
                            )
                            .child(if index {
                                let header = div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_color(p.muted)
                                    .child(div().flex_1().child(tr("已选字段")))
                                    .child(div().w(px(58.)).text_center().child(tr("排序")))
                                    .when(mysql_prefix, |h| {
                                        h.child(div().w(px(72.)).child(tr("前缀长度")))
                                    })
                                    .child(div().w(px(76.)));
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(header)
                                    .child(ordered)
                            } else {
                                pane("已选字段（按顺序）").child(ordered)
                            }),
                    );
                } else {
                    root = root.child(available);
                }
            }
        }
        let body = root.when_some(self.validation.as_ref(), |r, error| {
            r.child(
                div()
                    .id("picker-validation")
                    .test_support()
                    .aria_label(error.clone())
                    .text_color(cx.global::<Theme>().danger)
                    .child(error.clone()),
            )
        });
        div().flex().flex_col().child(body).child(
            dialogs::footer(cx)
                .when(sqlite_index && self.sqlite_keys.is_none(), |d| {
                    d.child(
                        dialogs::button("sqlite-index-edit-keys")
                            .small()
                            .label(tr("编辑表达式…"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let keys = match &this.choices {
                                    Some(Ok(choices)) => {
                                        choices.value(&this.current, this.pick, this.driver)
                                    }
                                    _ => this.current.clone(),
                                };
                                let input = cx.new(|cx| {
                                    InputState::new(window, cx)
                                        .placeholder(tr("如 lower(name), created_at DESC"))
                                        .default_value(keys)
                                });
                                input.update(cx, |input, cx| input.focus(window, cx));
                                this.sqlite_keys = Some(input);
                                this.validation = None;
                                cx.notify();
                            })),
                    )
                })
                .child(
                    dialogs::button("picker-cancel")
                        .ghost()
                        .label(tr("取消"))
                        .on_click(|_, w, cx| w.close_dialog(cx)),
                )
                .when(multi, |d| {
                    d.child(
                        dialogs::button("picker-apply")
                            .primary()
                            .label(tr("确定"))
                            .disabled(
                                self.sqlite_keys.is_none() && !matches!(self.choices, Some(Ok(_))),
                            )
                            .on_click(cx.listener(|this, _, w, cx| this.apply(w, cx))),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Choices, DriverKind, PickKind};

    #[test]
    fn reordering_loaded_index_terms_preserves_expressions_and_quotes_new_keys() {
        let driver = DriverKind::Postgres;
        let pick = PickKind::IndexFields;
        let before = r#"lower(code),   "x,y" DESC, code"#;
        let mut choices = Choices::new(
            ["code", "x,y", "lower(code)", "k\"2"]
                .map(str::to_owned)
                .to_vec(),
            pick,
            before,
            driver,
        )
        .unwrap();
        assert_eq!(choices.value(before, pick, driver), before);
        assert_eq!(choices.selected, [4, 1, 0]);
        choices.selected.swap(0, 1);
        choices.selected.push(3);
        assert_eq!(
            choices.value(before, pick, driver),
            r#""x,y" DESC, lower(code), code, "k""2""#
        );
    }
}
