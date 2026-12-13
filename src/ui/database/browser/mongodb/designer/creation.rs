use super::*;
use ::mongodb::bson::{Document, doc};
use devkit::database::catalog::mongo::NewCollectionDesign;
use gpui_kit::component::checkbox::Checkbox;

const UNTITLED: &str = "Untitled";
const YES_NO: &[(&str, &str)] = &[("true", "是"), ("false", "否")];
const COLLATION: [(&str, &str, &[(&str, &str)]); 8] = [
    ("大小写级别", "caseLevel", YES_NO),
    (
        "大小写优先",
        "caseFirst",
        &[
            ("upper", "大写优先"),
            ("lower", "小写优先"),
            ("off", "关闭"),
        ],
    ),
    (
        "强度",
        "strength",
        &[("1", "1"), ("2", "2"), ("3", "3"), ("4", "4"), ("5", "5")],
    ),
    ("数值排序", "numericOrdering", YES_NO),
    (
        "替代处理",
        "alternate",
        &[("non-ignorable", "non-ignorable"), ("shifted", "shifted")],
    ),
    (
        "最大变量",
        "maxVariable",
        &[("punct", "标点和空格"), ("space", "空格")],
    ),
    ("逆向比较重音", "backwards", YES_NO),
    ("规范化", "normalization", YES_NO),
];

#[derive(Clone, Copy)]
enum CollectionToggle {
    Capped,
    Clustered,
    Expire,
}

pub(super) struct CreationOptions {
    capped: bool,
    size: Entity<InputState>,
    max: Entity<InputState>,
    clustered: bool,
    cluster_name: Entity<InputState>,
    expire: bool,
    expire_seconds: Entity<InputState>,
    preimages: bool,
    locale: Entity<InputState>,
    collation: BTreeMap<&'static str, &'static str>,
    _inputs: Vec<Subscription>,
}

impl CreationOptions {
    fn new(window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let size = cx.new(|cx| InputState::new(window, cx));
        let max = cx.new(|cx| InputState::new(window, cx));
        let cluster_name = cx.new(|cx| InputState::new(window, cx).placeholder("_id_"));
        let expire_seconds = cx.new(|cx| InputState::new(window, cx));
        let locale = cx.new(|cx| InputState::new(window, cx).placeholder(tr("默认（simple）")));
        let inputs = [&size, &max, &cluster_name, &expire_seconds, &locale]
            .into_iter()
            .map(|input| cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()))
            .collect();
        Self {
            capped: false,
            size,
            max,
            clustered: false,
            cluster_name,
            expire: false,
            expire_seconds,
            preimages: false,
            locale,
            collation: BTreeMap::new(),
            _inputs: inputs,
        }
    }

    fn edited(&self, cx: &App) -> bool {
        self.capped
            || self.clustered
            || self.preimages
            || !self.locale.read(cx).value().trim().is_empty()
    }

    fn command_fields(&self, cx: &App) -> anyhow::Result<Document> {
        let mut fields = Document::new();
        let integer = |input: &Entity<InputState>, label: &str, min: i64| -> anyhow::Result<i64> {
            let value = input
                .read(cx)
                .value()
                .trim()
                .parse::<i64>()
                .with_context(|| format!("{label}须为整数"))?;
            anyhow::ensure!(value >= min, "{label}须大于或等于 {min}");
            Ok(value)
        };
        if self.capped {
            fields.insert("capped", true);
            fields.insert("size", integer(&self.size, "最大大小", 1)?);
            if !self.max.read(cx).value().trim().is_empty() {
                fields.insert("max", integer(&self.max, "最大文档数", 1)?);
            }
        }
        if self.clustered {
            let mut cluster = doc! {"key": {"_id": 1}, "unique": true};
            let name = self.cluster_name.read(cx).value();
            if !name.trim().is_empty() {
                cluster.insert("name", name.trim());
            }
            fields.insert("clusteredIndex", cluster);
            if self.expire {
                fields.insert(
                    "expireAfterSeconds",
                    integer(&self.expire_seconds, "过期秒数", 0)?,
                );
            }
        }
        if self.preimages {
            fields.insert("changeStreamPreAndPostImages", doc! {"enabled": true});
        }
        let locale = self.locale.read(cx).value();
        let locale = locale.trim();
        if !locale.is_empty() {
            let mut collation = doc! {"locale": locale};
            if locale != "simple" {
                for (&key, &value) in &self.collation {
                    let value = match key {
                        "strength" => Bson::Int32(value.parse().expect("fixed strength choices")),
                        "caseLevel" | "numericOrdering" | "backwards" | "normalization" => {
                            Bson::Boolean(value == "true")
                        }
                        _ => Bson::String(value.into()),
                    };
                    collation.insert(key, value);
                }
            }
            fields.insert("collation", collation);
        }
        Ok(fields)
    }
}

pub(in crate::ui::database::browser) struct NewCollectionDraft {
    pub(in crate::ui::database::browser) tab_order: u64,
    pub(in crate::ui::database::browser) database: String,
    pub(in crate::ui::database::browser) focus: FocusHandle,
    pub(super) design: CollectionDesigner,
    pub(super) part: usize,
    pub(in crate::ui::database::browser) saving: bool,
    pub(in crate::ui::database::browser::mongodb) error: Option<String>,
    pub(super) options: CreationOptions,
    _config_inputs: [Subscription; 2],
}

impl NewCollectionDraft {
    pub(super) fn preview_target(&self) -> TableRef {
        mongo_target(&self.database, UNTITLED)
    }

    pub(in crate::ui::database::browser) fn edited(&self, cx: &App) -> bool {
        let design = &self.design;
        self.options.edited(cx)
            || design.dirty()
            || design.rule.read(cx).value().as_ref() != design.original.rule
            || [&design.storage, &design.index_defaults]
                .iter()
                .any(|input| !input.read(cx).value().trim().is_empty())
    }

    pub(super) fn plan(&self, cx: &App) -> anyhow::Result<NewCollectionDesign> {
        let mut options = self.options.command_fields(cx)?;
        let changes = self.design.changes(cx);
        if let Some((original, edited)) = changes.validation {
            options.extend(edited.changes_from(&original)?);
        }
        for (key, name, field) in [
            ("storageEngine", "存储引擎", &self.design.storage),
            (
                "indexOptionDefaults",
                "索引选项",
                &self.design.index_defaults,
            ),
        ] {
            let value = field.read(cx).value();
            if !value.trim().is_empty() {
                let doc = mongo::document(&value)
                    .with_context(|| format!("{name}须为 Extended JSON 对象"))?;
                if !doc.is_empty() {
                    options.insert(key, doc);
                }
            }
        }
        Ok(NewCollectionDesign {
            options: Bson::Document(options).into_canonical_extjson(),
            indexes: changes.add_indexes,
        })
    }
}

impl DatabaseActions<'_> {
    pub(in crate::ui::database::browser) fn open_new_collection_design(
        &mut self,
        target: &TableTarget,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let database = target.table.database.clone();
        let Some(connection) = target.connection(self.database) else {
            return;
        };
        if !connection.catalog_scope_ready(Some(&database)) {
            return;
        }
        let i = self.database.connection_index(&target.connection).unwrap();
        let key = rand::random::<usize>();
        let design = CollectionDesigner::new(&Value::Null, false, key as u64, window, cx);
        let config_inputs = [&design.storage, &design.index_defaults]
            .map(|input| cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
        let draft = NewCollectionDraft {
            tab_order: self.database.tabs.allocate(),
            focus: cx.focus_handle(),
            database,
            design,
            options: CreationOptions::new(window, cx),
            part: 0,
            saving: false,
            error: None,
            _config_inputs: config_inputs,
        };
        draft.focus.focus(window, cx);
        self.database.active = Some(target.connection.clone());
        self.database.selected_group = None;
        let browse = &mut self.database.connections[i].browse;
        browse.new_collections.insert(key, draft);
        browse.page = DatabasePage::NewCollection(key);
        cx.notify();
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui) fn new_collection_center(
        &self,
        key: usize,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let connection = &self.database.connections
            [self.database.index().expect("active collection connection")];
        let draft = &connection.browse.new_collections[&key];
        let target = TableTarget::new(connection, &mongo_target(&draft.database, ""));
        self.mongo_design_center(target, None, Some((key, draft)), cx)
    }
}

impl DatabaseState {
    pub(super) fn active_new_collection_mut(
        &mut self,
        key: usize,
    ) -> Option<&mut NewCollectionDraft> {
        let i = self.connection_index(self.active.as_deref()?)?;
        let browse = &mut self.connections[i].browse;
        if browse.page != DatabasePage::NewCollection(key) {
            return None;
        }
        browse.new_collections.get_mut(&key)
    }
}

impl DatabaseActions<'_> {
    pub(in crate::ui::database::browser) fn prompt_new_collection_name(
        &mut self,
        target: &TableTarget,
        key: usize,
        close_after_save: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = target.connection(self.database) else {
            return;
        };
        if connection.browse.page != DatabasePage::NewCollection(key)
            || !connection.catalog_scope_ready(Some(&target.table.database))
        {
            return;
        }
        let draft = &connection.browse.new_collections[&key];
        if draft.saving {
            return;
        }
        if let Err(error) = draft
            .plan(cx)
            .and_then(|plan| plan.commands(&draft.preview_target()))
        {
            self.database.active_new_collection_mut(key).unwrap().error =
                Some(format!("{error:#}"));
            cx.notify();
            return;
        }
        let scope = target.clone();
        self.database.active_new_collection_mut(key).unwrap().error = None;
        object_form(
            "保存集合",
            None,
            vec![("mongo-collection-name", "集合名", String::new())],
            false,
            move |this, names, _, window, cx| {
                let name = names[0].trim();
                mongo::collection_name(name)?;
                let connection = scope
                    .connection(&this.database)
                    .context("数据库连接已关闭")?;
                anyhow::ensure!(
                    connection.browse.page == DatabasePage::NewCollection(key),
                    "集合设计页已切换"
                );
                let draft = connection
                    .browse
                    .new_collections
                    .get(&key)
                    .context("集合设计页已关闭")?;
                let table = mongo_target(&scope.table.database, name);
                let design = draft.plan(cx)?;
                design.commands(&table)?;
                this.database_actions().run_mongo_design_save(
                    scope.clone(),
                    Operation::CreateCollectionDesign { table, design },
                    "创建集合",
                    close_after_save,
                    window,
                    cx,
                )
            },
            window,
            cx,
        );
    }
}

impl DatabaseView<'_> {
    pub(super) fn mongo_collection_options(
        &self,
        key: Option<usize>,
        draft: Option<&CreationOptions>,
        stored: &Value,
        token: u64,
        existing_preimages: Option<(bool, bool)>,
        editable: bool,
        palette: &Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let capped = draft.map_or(stored["capped"].as_bool().unwrap_or(false), |d| d.capped);
        let cluster = &stored["clusteredIndex"];
        let clustered = draft.map_or(cluster.is_object(), |d| d.clustered);
        let expire = draft.map_or(!stored["expireAfterSeconds"].is_null(), |d| d.expire);
        let preimages = draft.map_or(
            existing_preimages.map_or_else(
                || {
                    stored["changeStreamPreAndPostImages"]["enabled"]
                        .as_bool()
                        .unwrap_or(false)
                },
                |(_, enabled)| enabled,
            ),
            |d| d.preimages,
        );
        let toggle = |id, label, kind, checked, enabled: bool, cx: &mut Context<Workbench>| {
            Checkbox::new(id)
                .label(label)
                .checked(checked)
                .disabled(key.is_none() || !editable || !enabled)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    if let Some(draft) = key
                        .and_then(|key| this.database.active_new_collection_mut(key))
                        .filter(|draft| !draft.saving)
                    {
                        match kind {
                            CollectionToggle::Capped => draft.options.capped = *checked,
                            CollectionToggle::Clustered => draft.options.clustered = *checked,
                            CollectionToggle::Expire => draft.options.expire = *checked,
                        }
                        cx.notify();
                    }
                }))
        };
        div()
            .id("mongo-design-collection-options")
            .test_support()
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(toggle(
                "mongo-create-capped",
                "固定集合",
                CollectionToggle::Capped,
                capped,
                !clustered,
                cx,
            ))
            .child(option_input(
                "mongo-create-size",
                "最大大小（字节）",
                draft.map(|d| &d.size),
                &stored["size"],
                editable && capped,
                palette,
            ))
            .child(option_input(
                "mongo-create-max",
                "最大文档数",
                draft.map(|d| &d.max),
                &stored["max"],
                editable && capped,
                palette,
            ))
            .child(toggle(
                "mongo-create-clustered",
                "聚簇集合",
                CollectionToggle::Clustered,
                clustered,
                !capped,
                cx,
            ))
            .child(option_input(
                "mongo-create-cluster-name",
                "聚簇索引名称",
                draft.map(|d| &d.cluster_name),
                &cluster["name"],
                editable && clustered,
                palette,
            ))
            .child(toggle(
                "mongo-create-expire",
                "在此之后过期",
                CollectionToggle::Expire,
                expire,
                clustered,
                cx,
            ))
            .child(option_input(
                "mongo-create-expire-seconds",
                "过期秒数",
                draft.map(|d| &d.expire_seconds),
                &stored["expireAfterSeconds"],
                editable && clustered && expire,
                palette,
            ))
            .child(
                Checkbox::new("mongo-create-preimages")
                    .label(tr("变更流前后镜像"))
                    .checked(preimages)
                    .disabled(!editable || (key.is_none() && existing_preimages.is_none()))
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        if let Some(key) = key {
                            if let Some(draft) = this
                                .database
                                .active_new_collection_mut(key)
                                .filter(|d| !d.saving)
                            {
                                draft.options.preimages = *checked;
                            }
                        } else if existing_preimages.is_some()
                            && let Some(design) = this.database.active_collection_design(token)
                            && let Some((_, enabled)) = &mut design.preimages
                        {
                            *enabled = *checked;
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    pub(super) fn mongo_collation_options(
        &self,
        key: Option<usize>,
        draft: Option<&CreationOptions>,
        collation: &Value,
        editable: bool,
        palette: &Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let locale = draft.map(|d| d.locale.read(cx).value());
        let custom = locale
            .as_ref()
            .is_some_and(|locale| !locale.trim().is_empty() && locale.trim() != "simple");
        let view = cx.entity().downgrade();
        let locales_view = view.clone();
        let locale = draft.map_or_else(
            || {
                div().child(
                    collation
                        .get("locale")
                        .and_then(Value::as_str)
                        .unwrap_or("simple")
                        .to_owned(),
                )
            },
            |draft| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .w_full()
                    .child(
                        div()
                            .id("mongo-create-locale")
                            .test_support()
                            .flex_1()
                            .child(Input::new(&draft.locale).small().disabled(!editable)),
                    )
                    .child(
                        Button::new("mongo-collation-locales")
                            .small()
                            .ghost()
                            .label(tr("选择"))
                            .disabled(!editable)
                            .dropdown_menu(move |mut menu, _, _| {
                                for (value, label) in [
                                    ("", "服务器默认"),
                                    ("simple", "simple"),
                                    ("zh", "zh · 中文"),
                                    ("zh@collation=pinyin", "zh · 拼音"),
                                    ("en", "en · 英语"),
                                    ("en_US", "en_US · 美式英语"),
                                ] {
                                    menu = menu.item(tree_menu_item(
                                        &locales_view,
                                        label,
                                        assets::IconName::Check,
                                        move |this, window, cx| {
                                            if let Some(draft) = key
                                                .and_then(|key| {
                                                    this.database.active_new_collection_mut(key)
                                                })
                                                .filter(|draft| !draft.saving)
                                            {
                                                draft.options.locale.update(cx, |input, cx| {
                                                    input.set_value(value, window, cx)
                                                });
                                                cx.notify();
                                            }
                                        },
                                    ));
                                }
                                menu
                            }),
                    )
            },
        );
        div()
            .id("mongo-design-collation")
            .test_support()
            .flex()
            .flex_col()
            .child(property("区域设置", locale, palette))
            .children(COLLATION.into_iter().map(|(label, field, choices)| {
                let value = draft
                    .and_then(|d| d.collation.get(field).map(|v| (*v).to_owned()))
                    .or_else(|| collation.get(field).map(design_field_text));
                let selected = value.as_deref().and_then(|value| {
                    choices
                        .iter()
                        .find(|(id, _)| *id == value)
                        .map(|(_, label)| *label)
                });
                let view = view.clone();
                let button = Button::new(SharedString::from(format!("mongo-collation-{field}")))
                    .small()
                    .label(selected.or(value.as_deref()).unwrap_or("默认").to_owned())
                    .disabled(!editable || !custom)
                    .dropdown_menu(move |mut menu, _, _| {
                        for (value, label) in
                            std::iter::once(("", "默认")).chain(choices.iter().copied())
                        {
                            menu = menu.item(tree_menu_item(
                                &view,
                                label,
                                assets::IconName::Check,
                                move |this, _, cx| {
                                    if let Some(draft) = key
                                        .and_then(|key| {
                                            this.database.active_new_collection_mut(key)
                                        })
                                        .filter(|draft| !draft.saving)
                                    {
                                        if value.is_empty() {
                                            draft.options.collation.remove(field);
                                        } else {
                                            draft.options.collation.insert(field, value);
                                        }
                                        cx.notify();
                                    }
                                },
                            ));
                        }
                        menu
                    });
                property(label, button, palette)
            }))
            .into_any_element()
    }
}

impl ConnectionBrowser {
    pub(in crate::ui::database::browser) fn remove_new_collection(&mut self, key: usize) {
        self.new_collections.remove(&key);
        if self.page == DatabasePage::NewCollection(key) {
            self.page = DatabasePage::Objects;
        }
    }
}

fn option_input(
    id: &'static str,
    label: &str,
    draft: Option<&Entity<InputState>>,
    stored: &Value,
    editable: bool,
    palette: &Palette,
) -> Div {
    let value = if let Some(input) = draft {
        Input::new(input)
            .small()
            .disabled(!editable)
            .into_any_element()
    } else {
        div()
            .child(if stored.is_null() {
                "默认".into()
            } else {
                design_field_text(stored)
            })
            .into_any_element()
    };
    property(
        label,
        div().id(id).test_support().w_full().child(value),
        palette,
    )
}
