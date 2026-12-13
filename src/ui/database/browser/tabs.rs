use super::*;
use crate::ui::tab_menu::{TabClose, tab_close_menu};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseState {
    Ready,
    Unsaved,
    Blocked,
}

impl DatabaseConnection {
    pub(super) fn tab_pages(&self) -> impl Iterator<Item = (u64, DatabasePage)> + '_ {
        self.main
            .tab_order
            .filter(|_| self.main.connected)
            .map(|order| (order, DatabasePage::Query(None)))
            .into_iter()
            .chain(
                self.query_tabs.iter().filter_map(|(&key, pane)| {
                    Some((pane.tab_order?, DatabasePage::Query(Some(key))))
                }),
            )
            .chain(
                self.browse
                    .tables
                    .iter()
                    .enumerate()
                    .map(|(index, table)| (table.tab_order, DatabasePage::Table(index))),
            )
            .chain(
                self.browse
                    .designs
                    .iter()
                    .map(|(&key, draft)| (draft.tab_order, DatabasePage::NewTable(key))),
            )
            .chain(
                self.browse
                    .new_collections
                    .iter()
                    .map(|(&key, draft)| (draft.tab_order, DatabasePage::NewCollection(key))),
            )
            .chain(
                self.browse
                    .catalog_editors
                    .iter()
                    .map(|(&key, editor)| (editor.tab_order, DatabasePage::CatalogEditor(key))),
            )
    }

    fn tab_close_state(&self, page: DatabasePage, cx: &App) -> CloseState {
        let (blocked, unsaved) = match page {
            DatabasePage::Query(None) => (self.main.working(), false),
            DatabasePage::Query(Some(key)) => (
                self.query_tabs[&key].working(),
                self.query_is_dirty(key, cx),
            ),
            DatabasePage::Table(index) => {
                let table = &self.browse.tables[index];
                (table.close_blocked(), table.design_dirty())
            }
            DatabasePage::NewTable(key) => {
                let draft = &self.browse.designs[&key];
                (draft.saving, draft.edited(cx))
            }
            DatabasePage::NewCollection(key) => {
                let draft = &self.browse.new_collections[&key];
                (draft.saving, draft.edited(cx))
            }
            DatabasePage::CatalogEditor(key) => {
                let editor = &self.browse.catalog_editors[&key];
                (editor.busy, editor.dirty(cx))
            }
            DatabasePage::Objects => unreachable!(),
        };
        if blocked {
            CloseState::Blocked
        } else if unsaved {
            CloseState::Unsaved
        } else {
            CloseState::Ready
        }
    }
}

impl ConnectionBrowser {
    pub(super) fn remove_table_or_design_tab(
        &mut self,
        page: DatabasePage,
        cx: &mut Context<Workbench>,
    ) {
        match page {
            DatabasePage::Table(index) => {
                let table = &self.tables[index];
                if table.es_find.is_some()
                    && let Some(session) = &self.session
                {
                    let response = session.load(BrowseRequest::ElasticsearchIndex {
                        table: table.object.clone(),
                        request: ElasticsearchIndexRequest::ReleasePaging,
                    });
                    cx.spawn(async move |_, _| {
                        let result = async {
                            response?.await.context("数据库浏览线程意外退出")??;
                            Ok::<_, anyhow::Error>(())
                        }
                        .await;
                        if let Err(error) = result {
                            log::warn!("释放 Elasticsearch 分页资源失败：{error:#}");
                        }
                    })
                    .detach();
                }
                self.remove_table_tab(index);
            }
            DatabasePage::NewTable(key) => self.remove_design(key),
            DatabasePage::NewCollection(key) => self.remove_new_collection(key),
            _ => unreachable!(),
        }
    }
}

impl DatabaseState {
    fn database_tab_by_order(&self, order: u64) -> Option<(usize, DatabasePage)> {
        self.connections
            .iter()
            .enumerate()
            .find_map(|(index, connection)| {
                connection
                    .tab_pages()
                    .find_map(|(candidate, page)| (candidate == order).then_some((index, page)))
            })
    }
}

impl DatabaseView<'_> {
    pub(super) fn database_tab_menu(
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        order: u64,
        index: usize,
        tab_count: usize,
        cx: &App,
    ) -> PopupMenu {
        let Some(entity) = view.upgrade() else {
            return menu;
        };
        let workbench = entity.read(cx);
        let Some((owner, page)) = workbench.database.database_tab_by_order(order) else {
            return menu;
        };
        let target = view.clone();
        let menu = tab_close_menu(menu, index, tab_count, move |close, window, cx| {
            let _ = target.update(cx, |this, cx| {
                this.database_actions()
                    .close_database_tabs(order, close, window, cx);
            });
        });
        if let DatabasePage::Query(Some(query)) = page {
            workbench.database.connections[owner].query_item_menu(view, menu.separator(), query)
        } else {
            menu
        }
    }
}

impl DatabaseActions<'_> {
    fn close_database_tabs(
        &mut self,
        order: u64,
        close: TabClose,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some((owner, page)) = self.database.database_tab_by_order(order) else {
            return;
        };
        if close == TabClose::This {
            let id = self.database.connections[owner].profile.id.clone();
            self.close_database_page(&id, page, window, cx);
            return;
        }

        let mut blocked = 0;
        let mut targets = Vec::new();
        for connection in &self.database.connections {
            for (candidate, page) in connection.tab_pages().filter(|(candidate, _)| match close {
                TabClose::Right => *candidate > order,
                TabClose::Others => *candidate != order,
                TabClose::All => true,
                TabClose::This => unreachable!(),
            }) {
                let state = connection.tab_close_state(page, cx);
                if state == CloseState::Blocked {
                    blocked += 1;
                } else {
                    targets.push((candidate, state));
                }
            }
        }
        let unsaved = targets
            .iter()
            .filter(|(_, state)| *state == CloseState::Unsaved)
            .count();
        if unsaved == 0 {
            self.finish_database_tab_batch(targets, blocked, window, cx);
            return;
        }

        let mut detail = format!(
            "将关闭 {} 个页签，其中 {unsaved} 个含有未保存的查询或设计修改。确认后将丢弃这些修改。",
            targets.len()
        );
        if blocked > 0 {
            detail.push_str(&format!(
                "有 {blocked} 个页签正在执行操作、含有暂存数据修改或持有事务，将继续保留。"
            ));
        }
        let answer = dialogs::confirm(
            "关闭数据库页签？",
            detail,
            Some("取消"),
            "不保存并关闭",
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.database_actions()
                        .finish_database_tab_batch(targets, 0, window, cx);
                });
            }
        })
        .detach();
    }

    fn finish_database_tab_batch(
        &mut self,
        targets: Vec<(u64, CloseState)>,
        mut blocked: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let mut closed_active = false;
        for (order, original_state) in targets {
            // Table indices shift as preceding tabs close. Resolve the stable order each time.
            let Some((owner, page)) = self.database.database_tab_by_order(order) else {
                continue;
            };
            let connection = &self.database.connections[owner];
            let state = connection.tab_close_state(page, cx);
            if state == CloseState::Blocked
                || (state == CloseState::Unsaved && original_state != CloseState::Unsaved)
            {
                blocked += 1;
                continue;
            }
            let id = connection.profile.id.clone();
            let generation = connection.generation;
            closed_active |=
                self.database.active.as_deref() == Some(&id) && connection.browse.page == page;
            match page {
                DatabasePage::Query(None) => self.close_database_page(&id, page, window, cx),
                DatabasePage::Query(Some(key)) => self.finish_close_query(&id, key, cx),
                DatabasePage::CatalogEditor(key) => {
                    self.remove_catalog_editor(&id, generation, key, cx);
                }
                DatabasePage::Table(_)
                | DatabasePage::NewTable(_)
                | DatabasePage::NewCollection(_) => {
                    self.database.connections[owner]
                        .browse
                        .remove_table_or_design_tab(page, cx);
                    cx.notify();
                }
                DatabasePage::Objects => unreachable!(),
            }
        }
        if closed_active {
            self.database.focus(window, cx);
        }
        if blocked > 0 {
            let _ = dialogs::confirm(
                "部分数据库页签未关闭",
                format!(
                    "有 {blocked} 个页签正在执行操作、持有事务或有未保存的修改，请处理后再关闭。"
                ),
                None,
                "知道了",
                window,
                cx,
            );
        }
    }
}
