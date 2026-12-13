use super::*;
use anyhow::{Result, ensure};
use devkit::database::data_transfer::{
    self as core_transfer, Action, Destination, Encoding, Endpoint, Mapping, Options, Progress,
    Transfer,
};
use futures::StreamExt;

mod run;
#[cfg(test)]
mod tests;
mod view;

#[derive(Clone)]
struct Profile {
    id: String,
    generation: u64,
    label: String,
    product: ConnectionType,
}
impl Profile {
    fn resolve<'a>(&self, db: &'a DatabaseState) -> Result<&'a DatabaseConnection> {
        let index = db
            .connection_index(&self.id)
            .context("连接已移除，请重新打开数据传输")?;
        let c = &db.connections[index];
        ensure!(
            c.generation == self.generation && c.profile.config.connection_type() == self.product,
            "连接已变化，请重新打开数据传输"
        );
        Ok(c)
    }
}

#[derive(Clone, Default)]
struct Scope {
    profile: Option<Profile>,
    database: String,
    schema: Option<String>,
}
impl Scope {
    fn ready(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| {
            !self.database.is_empty()
                && (!p.product.driver().has_schema_catalog() || self.schema.is_some())
        })
    }
    fn label(&self) -> String {
        let mut names = vec![
            self.profile.as_ref().map_or("", |p| p.label.as_str()),
            &self.database,
        ];
        if let Some(schema) = &self.schema {
            names.push(schema)
        }
        names.join(" / ")
    }
    fn connection<'a>(&self, db: &'a DatabaseState) -> Result<&'a DatabaseConnection> {
        self.profile.as_ref().context("请选择连接")?.resolve(db)
    }
    fn endpoint(&self, db: &DatabaseState) -> Result<Endpoint> {
        let c = self.connection(db)?;
        Ok(Endpoint {
            config: c.profile.config.for_query(&self.database)?,
            password: if c.main.connected {
                &c.password
            } else {
                c.saved_password()
            }
            .to_owned(),
            schema: self.schema.clone(),
        })
    }
}

#[derive(Default)]
struct Side {
    scope: Scope,
    databases: Vec<String>,
    schemas: Vec<String>,
    tables: BTreeMap<String, String>,
    error: Option<String>,
    loading: Option<Task<()>>,
}
impl Side {
    fn ready(&self) -> bool {
        self.scope.ready() && self.loading.is_none() && self.error.is_none()
    }
}

struct Picker {
    input: Entity<SelectState<SearchableVec<SharedString>>>,
    _sub: Subscription,
}
struct Item {
    name: String,
    selected: bool,
    rename: Option<(Entity<InputState>, Subscription)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Location,
    Objects,
    Confirm,
    Running,
    Finished,
}

struct TransferWindow {
    owner: WeakEntity<Workbench>,
    workbench: AnyWindowHandle,
    profiles: Vec<Profile>,
    sides: [Side; 2],
    pickers: Vec<Picker>,
    preselect: Option<String>,
    file_mode: bool,
    path: Option<PathBuf>,
    encoding: Encoding,
    replace: bool,
    options: Options,
    editing: Option<Options>,
    step: Step,
    items: Vec<Item>,
    search: Entity<InputState>,
    _search: Subscription,
    error: Option<String>,
    waiting: bool,
    dirty: bool,
    cancel: Arc<AtomicBool>,
    status: Vec<String>,
    summary: String,
}

impl DatabaseConnection {
    pub(super) fn data_transfer_item(
        &self,
        view: &WeakEntity<Workbench>,
        table: Option<&TableRef>,
    ) -> PopupMenuItem {
        let id = self.profile.id.clone();
        let generation = self.generation;
        let initial = table.cloned();
        let disabled = self.browse.operations.submitting()
            || table.is_some_and(|t| !t.name.is_empty() && !self.browse.can_change_table(t, false));
        tree_menu_item(
            view,
            "数据传输…",
            assets::IconName::ArrowRightLeft,
            move |wb, w, cx| {
                let Some(idx) = wb.database.connection_index(&id) else {
                    return;
                };
                if wb.database.connections[idx].generation != generation {
                    return;
                }
                let mut profiles = vec![];
                for c in &wb.database.connections {
                    if !c.profile.config.kind().is_sql() {
                        continue;
                    }
                    let product = c.profile.config.connection_type();
                    let mut label = format!("{} · {}", c.profile.name, product.name());
                    if wb
                        .database
                        .connections
                        .iter()
                        .filter(|other| {
                            other.profile.name == c.profile.name
                                && other.profile.config.connection_type() == product
                        })
                        .count()
                        > 1
                    {
                        label = format!("{} · {}", profiles.len() + 1, label);
                    }
                    profiles.push(Profile {
                        id: c.profile.id.clone(),
                        generation: c.generation,
                        label,
                        product,
                    });
                }
                let source = Scope {
                    profile: profiles.iter().find(|p| p.id == id).cloned(),
                    database: initial
                        .as_ref()
                        .map(|t| t.database.clone())
                        .unwrap_or_default(),
                    schema: initial.as_ref().and_then(|t| t.schema.clone()),
                };
                let preselect = initial
                    .as_ref()
                    .filter(|t| !t.name.is_empty())
                    .map(|t| t.name.clone());
                let owner = cx.entity().downgrade();
                let workbench = w.window_handle();
                let bounds = Bounds::centered(None, size(px(840.), px(646.)), cx);
                let open = gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        window_min_size: Some(size(px(680.), px(520.))),
                        ..gpui_kit::component::TitleBar::window_options()
                    },
                    cx,
                    move |w, cx| {
                        w.set_window_title(tr("数据传输"));
                        cx.new(|cx: &mut Context<TransferWindow>| {
                            let view = cx.entity().downgrade();
                            w.on_window_should_close(cx, move |w, cx| {
                                view.update(cx, |s, cx| {
                                    if s.waiting || s.step == Step::Running {
                                        return false;
                                    }
                                    if !s.dirty {
                                        return true;
                                    }
                                    s.close(w, cx);
                                    false
                                })
                                .unwrap_or(true)
                            });
                            let search =
                                cx.new(|cx| InputState::new(w, cx).placeholder(tr("搜索表名…")));
                            let sub = cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify());
                            let mut s = TransferWindow {
                                owner,
                                workbench,
                                profiles,
                                sides: [
                                    Side {
                                        scope: source,
                                        ..Default::default()
                                    },
                                    Side::default(),
                                ],
                                pickers: vec![],
                                preselect,
                                file_mode: false,
                                path: None,
                                encoding: Encoding::Utf8,
                                replace: false,
                                options: Options::default(),
                                editing: None,
                                step: Step::Location,
                                items: vec![],
                                search,
                                _search: sub,
                                error: None,
                                waiting: false,
                                dirty: false,
                                cancel: Arc::new(false.into()),
                                status: vec![],
                                summary: String::new(),
                            };
                            s.load(0, w, cx);
                            s
                        })
                    },
                );
                if let Err(e) = open {
                    wb.status.message = format!("无法打开数据传输：{e:#}");
                    wb.status.error = true;
                    cx.notify()
                }
            },
        )
        .disabled(disabled)
    }
}

async fn catalog(browser: &Browser, request: BrowseRequest, system: bool) -> Result<Vec<String>> {
    Ok(
        match browser.load(request)?.await.context("目录线程退出")?? {
            BrowseReply::Namespaces(list) => list
                .into_iter()
                .filter(|n| n.can_open && (system || !n.system))
                .map(|n| n.name)
                .collect(),
            BrowseReply::Names(names) => names,
            BrowseReply::Tables(list) => list.into_iter().map(|t| t.table.name).collect(),
            _ => anyhow::bail!("目录查询未返回预期结果"),
        },
    )
}

impl TransferWindow {
    fn kind(&self) -> DriverKind {
        self.sides[0]
            .scope
            .profile
            .as_ref()
            .unwrap()
            .product
            .driver()
    }
    fn busy(&self) -> bool {
        self.waiting || self.step == Step::Running
    }
    fn rebuild_pickers(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.pickers.clear();
        for i in 0..2 {
            let s = &self.sides[i];
            let profiles: Vec<_> = self
                .profiles
                .iter()
                .filter(|p| {
                    i == 0
                        || self.sides[0]
                            .scope
                            .profile
                            .as_ref()
                            .is_some_and(|a| p.product == a.product)
                })
                .map(|p| p.label.clone())
                .collect();
            for (j, (list, selected)) in [
                (
                    &profiles,
                    s.scope.profile.as_ref().map(|p| p.label.as_str()),
                ),
                (&s.databases, Some(s.scope.database.as_str())),
                (&s.schemas, s.scope.schema.as_deref()),
            ]
            .into_iter()
            .enumerate()
            {
                let mut items = list
                    .iter()
                    .cloned()
                    .map(SharedString::from)
                    .collect::<Vec<_>>();
                let active = selected.filter(|v| !v.is_empty()).map(|v| {
                    let index = items
                        .iter()
                        .position(|name| name.as_str() == v)
                        .unwrap_or_else(|| {
                            items.push(v.to_owned().into());
                            items.len() - 1
                        });
                    IndexPath::new(index)
                });
                let input = cx.new(|cx| {
                    SelectState::new(SearchableVec::new(items), active, w, cx).searchable(true)
                });
                let sub = cx.subscribe_in(&input, w, move |s, _, event, w, cx| {
                    if let SelectEvent::Confirm(Some(name)) = event {
                        s.choose(i, j, name.to_string(), w, cx);
                    }
                });
                self.pickers.push(Picker { input, _sub: sub });
            }
        }
        cx.notify();
    }
    fn choose(&mut self, i: usize, j: usize, name: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.step != Step::Location {
            return;
        }
        let scope = &mut self.sides[i].scope;
        match j {
            0 => {
                let Some(profile) = self.profiles.iter().find(|p| p.label == name).cloned() else {
                    return;
                };
                if scope.profile.as_ref().is_some_and(|p| p.id == profile.id) {
                    return;
                }
                *scope = Scope {
                    profile: Some(profile),
                    ..Default::default()
                };
                if i == 0 {
                    self.sides[1] = Side::default();
                    self.options = Options::default();
                }
            }
            1 => {
                if scope.database == name {
                    return;
                }
                scope.database = name;
                scope.schema = None;
            }
            _ => {
                if scope.schema.as_ref() == Some(&name) {
                    return;
                }
                scope.schema = Some(name);
            }
        }
        let side = &mut self.sides[i];
        if j == 0 {
            side.databases.clear()
        }
        if j < 2 {
            side.schemas.clear()
        }
        side.tables.clear();
        if i == 0 {
            self.preselect = None;
            self.items.clear();
            self.search.update(cx, |s, cx| s.set_value("", w, cx));
        }
        self.replace = false;
        self.dirty = true;
        self.load(i, w, cx);
    }
    fn load(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let mut scope = self.sides[i].scope.clone();
        let owner = self.owner.clone();
        let task = cx.spawn_in(w, async move |view, cx| {
            let result = async {
                let (browser, kind, system) = owner.update(cx, |wb, _| -> Result<_> {
                    let c = scope.connection(&wb.database)?;
                    let password = if c.main.connected {
                        &c.password
                    } else {
                        c.saved_password()
                    };
                    Ok((
                        Browser::new(c.profile.config.clone(), password.into())?,
                        c.profile.config.kind(),
                        c.shows_system_objects(),
                    ))
                })??;
                let root = if matches!(kind, DriverKind::Sqlite | DriverKind::Dameng) {
                    BrowseRequest::Databases
                } else {
                    BrowseRequest::Namespaces { database: None }
                };
                let dbs = catalog(&browser, root, system).await?;
                if kind == DriverKind::Sqlite {
                    scope.database = "main".into()
                }
                ensure!(
                    scope.database.is_empty() || dbs.contains(&scope.database),
                    "当前数据库不可用"
                );
                let schemas = if !scope.database.is_empty() && kind.has_schema_catalog() {
                    catalog(
                        &browser,
                        BrowseRequest::Namespaces {
                            database: Some(scope.database.clone()),
                        },
                        system,
                    )
                    .await?
                } else {
                    vec![]
                };
                ensure!(
                    scope.schema.as_ref().is_none_or(|s| schemas.contains(s)),
                    "当前模式不可用"
                );
                let tables = if scope.ready() {
                    catalog(
                        &browser,
                        BrowseRequest::Tables {
                            database: scope.database.clone(),
                            schema: scope.schema.clone(),
                        },
                        system,
                    )
                    .await?
                } else {
                    vec![]
                };
                Ok::<_, anyhow::Error>((dbs, schemas, tables))
            }
            .await;
            let _ = view.update_in(cx, |s, w, cx| {
                let kind = s.kind();
                let side = &mut s.sides[i];
                side.loading = None;
                match result {
                    Ok((dbs, schemas, tables)) => {
                        side.scope = scope;
                        side.databases = dbs;
                        side.schemas = schemas;
                        if i == 0 {
                            let initial = s.preselect.take();
                            let mut old = std::mem::take(&mut s.items)
                                .into_iter()
                                .map(|item| (item.name.clone(), item))
                                .collect::<BTreeMap<_, _>>();
                            s.items = tables
                                .iter()
                                .map(|name| {
                                    old.remove(name).unwrap_or_else(|| Item {
                                        name: name.clone(),
                                        selected: initial.as_ref() == Some(name),
                                        rename: None,
                                    })
                                })
                                .collect();
                            if initial.is_some_and(|t| !tables.contains(&t)) {
                                s.error = Some("预选的表已不存在，请重新选择".into())
                            }
                        }
                        side.tables = tables
                            .into_iter()
                            .map(|t| (core_transfer::name_key(kind, &t), t))
                            .collect();
                    }
                    Err(e) => {
                        let reason = if e.downcast_ref::<std::io::Error>().is_some() {
                            "请检查网络和文件路径"
                        } else {
                            "请检查连接状态、所选目录和访问权限"
                        };
                        side.error = Some(format!("加载目录失败，{reason}"));
                    }
                }
                s.rebuild_pickers(w, cx);
            });
        });
        self.sides[i].loading = Some(task);
        self.sides[i].error = None;
        self.rebuild_pickers(w, cx);
    }
    fn swap(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.sides.iter().any(|s| !s.ready()) || self.file_mode {
            return;
        }
        self.sides.swap(0, 1);
        self.items = self.sides[0]
            .tables
            .values()
            .map(|name| Item {
                name: name.clone(),
                selected: false,
                rename: None,
            })
            .collect();
        self.search.update(cx, |s, cx| s.set_value("", w, cx));
        self.replace = false;
        self.dirty = true;
        self.error = None;
        self.rebuild_pickers(w, cx);
    }
    fn select_file(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let prompt = dialogs::save_file("transfer.sql", cx);
        self.waiting = true;
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let path = prompt.await;
            let _ = view.update(cx, |s, cx| {
                s.waiting = false;
                match path {
                    Ok(Some(p)) => {
                        s.path = Some(p);
                        s.error = None;
                        s.dirty = true;
                    }
                    Ok(None) => {}
                    Err(e) => s.error = Some(format!("选择文件失败：{e}")),
                }
                cx.notify()
            });
        })
        .detach()
    }
    fn mapped(&self, item: &Item, cx: &App) -> Mapping {
        let target = item
            .rename
            .as_ref()
            .map(|(input, _)| input.read(cx).value().to_string())
            .unwrap_or_else(|| item.name.clone());
        let conflict = !self.file_mode
            && self.sides[1]
                .tables
                .contains_key(&core_transfer::name_key(self.kind(), &target));
        let action = if !conflict {
            Action::Create
        } else if self.replace {
            Action::Replace
        } else {
            Action::Skip
        };
        Mapping {
            source: item.name.clone(),
            target,
            action,
        }
    }
    fn mappings(&self, cx: &App) -> Vec<Mapping> {
        self.items
            .iter()
            .filter(|it| it.selected)
            .map(|it| self.mapped(it, cx))
            .collect()
    }
    fn rename(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        let item = &mut self.items[i];
        let input = cx.new(|cx| InputState::new(w, cx).default_value(item.name.clone()));
        let sub = cx.subscribe(&input, |s, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                s.dirty = true;
                s.error = None;
                cx.notify()
            }
        });
        input.read(cx).focus_handle(cx).focus(w, cx);
        item.rename = Some((input, sub));
        cx.notify()
    }
    fn location_ready(&self) -> bool {
        self.sides[0].ready()
            && if self.file_mode {
                self.path.is_some()
            } else {
                self.sides[1].ready()
            }
    }
    fn validate_location(&self, cx: &App) -> Result<()> {
        ensure!(self.location_ready(), "请完整选择源和目标");
        let wb = self.owner.upgrade().context("工作台已关闭")?;
        let db = &wb.read(cx).database;
        let source = self.sides[0].scope.endpoint(db)?;
        if self.file_mode {
            let path = self.path.as_ref().context("请选择保存位置")?;
            for c in &db.connections {
                core_transfer::check_output(&c.profile.config, path)?
            }
        } else {
            let dest = self.sides[1].scope.endpoint(db)?;
            core_transfer::check_pair(
                &source.config,
                source.schema.as_deref(),
                &dest.config,
                dest.schema.as_deref(),
            )?;
        }
        Ok(())
    }
    fn next(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let result = match self.step {
            Step::Location => self
                .validate_location(cx)
                .map(|_| self.step = Step::Objects),
            Step::Objects => core_transfer::check_names(self.kind(), &self.mappings(cx))
                .map(|_| self.step = Step::Confirm),
            Step::Confirm => self.confirm(w, cx),
            _ => return,
        };
        self.error = result.err().map(|e| e.to_string());
        cx.notify()
    }
    fn confirm(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let replacements = self
            .mappings(cx)
            .into_iter()
            .filter(|m| m.action == Action::Replace)
            .map(|m| m.target)
            .collect::<Vec<_>>();
        if replacements.is_empty() {
            return self.run(w, cx);
        }
        let prompt = dialogs::confirm(
            tr("确认重建同名表"),
            format!(
                "{} · {} 张表\n{}\n删除后重建会丢失原表结构和数据，部分数据库的建表操作无法回滚。",
                self.sides[1].scope.label(),
                replacements.len(),
                replacements.join("、")
            ),
            Some("取消"),
            "删除后重建",
            w,
            cx,
        );
        self.waiting = true;
        cx.spawn_in(w, async move |view, cx| {
            let yes = prompt.await == Ok(true);
            let _ = view.update_in(cx, |s, w, cx| {
                s.waiting = false;
                if yes {
                    s.error = s.run(w, cx).err().map(|e| e.to_string())
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if !self.dirty {
            w.remove_window();
            return;
        }
        let prompt = dialogs::confirm(
            tr("放弃传输设置？"),
            tr("关闭窗口会丢失当前的传输设置。"),
            Some("取消"),
            "放弃修改",
            w,
            cx,
        );
        self.waiting = true;
        cx.spawn_in(w, async move |view, cx| {
            let yes = prompt.await == Ok(true);
            let _ = view.update_in(cx, |s, w, cx| {
                s.waiting = false;
                if yes {
                    w.remove_window()
                }
                cx.notify()
            });
        })
        .detach()
    }
}
