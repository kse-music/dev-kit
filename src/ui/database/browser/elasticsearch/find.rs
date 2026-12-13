use super::*;
use devkit::database::catalog::ElasticsearchFind;

const FIND_FIELDS: [(&str, &str); 4] = [
    ("MUST", "title = hello, status term active"),
    ("SHOULD", "tag term preferred"),
    ("MUST_NOT", "archived term true"),
    ("ORDER", "createdAt desc, id asc"),
];

pub(in crate::ui::database::browser) struct ElasticsearchFindControls {
    inputs: [Entity<InputState>; 4],
    pub(in crate::ui::database::browser) applied: ElasticsearchFind,
}

impl ElasticsearchFindControls {
    pub(in crate::ui::database::browser) fn new(
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        Self {
            inputs: FIND_FIELDS.map(|(_, placeholder)| {
                cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
            }),
            applied: ElasticsearchFind::default(),
        }
    }

    fn read(&self, cx: &App) -> ElasticsearchFind {
        let [must, should, must_not, order] = self
            .inputs
            .each_ref()
            .map(|input| input.read(cx).value().to_string());
        ElasticsearchFind {
            must,
            should,
            must_not,
            order,
        }
    }

    pub(in crate::ui::database::browser) fn sync(
        &mut self,
        find: ElasticsearchFind,
        window: &mut Window,
        cx: &mut App,
    ) {
        for (input, value) in
            self.inputs
                .iter()
                .zip([&find.must, &find.should, &find.must_not, &find.order])
        {
            input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
        }
        self.applied = find;
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui::database::browser) fn elasticsearch_find_bar(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        controls: &ElasticsearchFindControls,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let token = table.token;
        let disabled = !TableTarget::new(connection, &table.object).can_change(connection);
        let palette = Palette::new(self.dark);
        find_panel::find_surface(&palette)
            .id("es-find-panel")
            .test_support()
            .child(div().flex().flex_wrap().gap_2().children(
                FIND_FIELDS.iter().zip(&controls.inputs).enumerate().map(
                    |(i, ((label, _), input))| {
                        div().flex_1().min_w(px(155.)).child(
                            find_panel::find_section(label, &palette).child(
                                Input::new(input)
                                    .id(("es-find-input", i))
                                    .aria_label(*label)
                                    .small()
                                    .disabled(disabled),
                            ),
                        )
                    },
                ),
            ))
            .child(
                div().flex().gap_2().children(
                    [
                        (false, "es-find-apply", "应用筛选和排序"),
                        (true, "es-find-clear", "清除"),
                    ]
                    .into_iter()
                    .map(|(clear, id, label)| {
                        Button::new(id)
                            .small()
                            .label(tr(label))
                            .disabled(disabled)
                            .when(clear, |button| button.ghost())
                            .when(!clear, |button| button.primary())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.database_actions()
                                    .apply_elasticsearch_find(token, clear, window, cx);
                            }))
                    }),
                ),
            )
            .into_any_element()
    }
}

impl DatabaseActions<'_> {
    fn apply_elasticsearch_find(
        &mut self,
        token: u64,
        clear: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some((connection, table)) = self.database.active_data_page(token) else {
            return;
        };
        let Some(controls) = &table.es_find else {
            return;
        };
        let target = TableTarget::new(connection, &table.object);
        if !target.can_change(connection) {
            return;
        }
        let find = if clear {
            ElasticsearchFind::default()
        } else {
            controls.read(cx)
        };
        if let Err(error) = find.search() {
            if let Some(table) = self.database.active_database_table_mut() {
                table.error = Some(format!("{error:#}"));
                cx.notify();
            }
            return;
        }
        self.load_database_table_with_find(
            target.connection,
            target.table,
            TableMode::Data,
            0,
            TableLoad::Filter(TableFind::Elasticsearch(find)),
            window,
            cx,
        );
    }
}
