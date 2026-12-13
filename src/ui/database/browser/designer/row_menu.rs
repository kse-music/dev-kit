use super::*;

#[derive(Clone)]
enum DesignRow {
    Field(FieldDesign),
    Object(ItemGroup, DesignItem),
}

impl DesignRow {
    fn name(&self) -> &str {
        match self {
            Self::Field(f) => &f.name,
            Self::Object(_, o) => &o.name,
        }
    }
    fn group(&self) -> Option<ItemGroup> {
        match self {
            Self::Field(_) => None,
            Self::Object(g, _) => Some(*g),
        }
    }
}

// Keep catalog identities and server execution context out of pasted definitions.
// The system clipboard token also invalidates our copy when another app replaces it.
struct DesignClipboard {
    token: String,
    driver: DriverKind,
    row: DesignRow,
}
impl gpui_kit::Global for DesignClipboard {}

impl DesignClipboard {
    fn read(cx: &App) -> Option<&Self> {
        let copy = cx.try_global::<Self>()?;
        let clip = cx.read_from_clipboard()?;
        (serde_json::from_str::<String>(clip.metadata()?).ok()? == copy.token).then_some(copy)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    Copy,
    Paste,
    Add,
    Insert,
    Duplicate,
    Delete,
    ToggleKey,
    Ascending,
    Descending,
    Unkey,
    Up,
    Down,
}

#[derive(Clone, Copy)]
struct Target {
    tab: u64,
    part: usize,
    row: Option<usize>,
}

impl Target {
    fn item(
        self,
        view: &WeakEntity<Workbench>,
        label: &str,
        command: Command,
        enabled: bool,
    ) -> PopupMenuItem {
        let view = view.clone();
        PopupMenuItem::new(tr(label).to_owned())
            .disabled(!enabled)
            .on_click(move |_, w, cx| {
                let _ = view.update(cx, |wb, cx| {
                    wb.database_actions()
                        .design_menu_command(self, command, w, cx)
                });
            })
    }
}

impl TableDesigner {
    fn row_copy(&self, index: usize) -> Option<DesignRow> {
        if let Some(g) = self.item_group() {
            Some(DesignRow::Object(
                g,
                self.draft.objects.items(g).get(index)?.detached(),
            ))
        } else {
            Some(DesignRow::Field(FieldDesign {
                source: None,
                key: None,
                key_descending: false,
                ..self.draft.fields.get(index)?.clone()
            }))
        }
    }

    fn select_menu_row(&mut self, row: Option<usize>) {
        self.cell = None;
        if let Some(g) = self.item_group() {
            self.item_selection[g as usize] = row;
        } else {
            self.selected = row;
        }
    }

    fn trigger_neighbor(&self, row: usize, up: bool) -> Option<usize> {
        let items = self.draft.objects.items(ItemGroup::Trigger);
        let timing = &items.get(row)?.qualifier;
        if up {
            (0..row).rev().find(|&i| items[i].qualifier == *timing)
        } else {
            (row + 1..items.len()).find(|&i| items[i].qualifier == *timing)
        }
    }

    fn insert_copy(&mut self, copy: DesignRow, row: Option<usize>) -> (usize, CellKind) {
        fn fresh_name(name: &str, mut exists: impl FnMut(&str) -> bool) -> String {
            if !exists(name) {
                return name.to_owned();
            }
            let mut candidate = format!("{name}_copy");
            let mut n = 2;
            while exists(&candidate) {
                candidate = format!("{name}_copy{n}");
                n += 1;
            }
            candidate
        }
        match copy {
            DesignRow::Field(mut f) => {
                let rows = &mut self.draft.fields;
                f.name = fresh_name(&f.name, |n| {
                    rows.iter().any(|o| o.name.eq_ignore_ascii_case(n))
                });
                let at = if self.catalog.is_none() || self.driver == DriverKind::Mysql {
                    row.map_or(rows.len(), |i| i + 1)
                } else {
                    rows.len()
                };
                rows.insert(at, f);
                (at, CellKind::Name)
            }
            DesignRow::Object(g, mut o) => {
                let rows = self.draft.objects.items_mut(g);
                o.name = fresh_name(&o.name, |n| {
                    rows.iter().any(|item| item.name.eq_ignore_ascii_case(n))
                });
                let at = row.map_or(rows.len(), |i| i + 1);
                rows.insert(at, o);
                (at, CellKind::Object(g, ItemCell::Name))
            }
        }
    }
}

impl DatabaseActions<'_> {
    pub(super) fn toggle_field_key(
        &mut self,
        row: usize,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if let Some((tab, _, _)) = self.database.design_menu_sheet() {
            self.design_menu_command(
                Target {
                    tab,
                    part: 0,
                    row: Some(row),
                },
                Command::ToggleKey,
                w,
                cx,
            );
        }
    }
}

impl DatabaseView<'_> {
    pub(super) fn design_row_buttons(
        &self,
        sheet: &TableDesigner,
        cx: &Context<Workbench>,
    ) -> Vec<Button> {
        use Command::*;
        use assets::IconName as I;
        let mut buttons = Vec::new();
        let Some((tab, _, _)) = self.database.design_menu_sheet() else {
            return buttons;
        };
        let group = sheet.item_group();
        let row = match group {
            None => sheet.selected,
            Some(g) => {
                sheet.item_selection[g as usize].filter(|&i| i < sheet.draft.objects.items(g).len())
            }
        };
        let target = Target {
            tab,
            part: sheet.part,
            row,
        };
        let actions: &[_] = if group.is_some() {
            &[
                ("design-object-add", "添加", I::CirclePlus, Add),
                ("design-object-delete", "删除", I::CircleMinus, Delete),
            ]
        } else {
            &[
                ("new-table-add-column", "添加字段", I::CirclePlus, Add),
                ("design-insert", "插入字段", I::CircleArrowLeft, Insert),
                ("table-drop-column", "删除字段", I::CircleMinus, Delete),
                ("design-key", "主键", I::KeyRound, ToggleKey),
                ("design-up", "上移", I::ArrowUp, Up),
                ("design-down", "下移", I::ArrowDown, Down),
            ]
        };
        for &(id, verb, icon, command) in actions {
            let enabled = self.database.design_command_enabled(target, command, None);
            let label = group.map_or_else(|| verb.to_owned(), |g| format!("{verb}{}", g.title()));
            buttons.push(
                Button::new(id)
                    .small()
                    .ghost()
                    .icon(action_icon(icon, enabled))
                    .label(tr(&label).to_owned())
                    .disabled(!enabled)
                    .on_click(cx.listener(move |wb, _, w, cx| {
                        wb.database_actions()
                            .design_menu_command(target, command, w, cx)
                    })),
            );
        }
        buttons
    }
}

impl DatabaseState {
    fn design_menu_sheet(&self) -> Option<(u64, &TableDesigner, bool)> {
        let c = &self.connections[self.index()?];
        match c.browse.tabs.page {
            DatabasePage::NewTable(k) => {
                let d = c.browse.tabs.designs.get(&k)?;
                Some((d.tab_order, &d.sheet, !d.saving))
            }
            DatabasePage::Table(i) => {
                let t = c.browse.tabs.tables.get(i)?;
                if t.mode != TableMode::Structure {
                    return None;
                }
                let sheet = t.designer.as_ref()?;
                Some((
                    t.tab_order,
                    sheet,
                    !t.busy()
                        && !t.data_pending()
                        && (sheet.driver != DriverKind::Sqlite || t.sqlite_design_writable),
                ))
            }
            _ => None,
        }
    }

    fn design_command_enabled(
        &self,
        target: Target,
        cmd: Command,
        clip: Option<&DesignClipboard>,
    ) -> bool {
        use Command::*;
        let Some((tab, s, writable)) = self.design_menu_sheet() else {
            return false;
        };
        if tab != target.tab || s.part != target.part {
            return false;
        }
        let group = s.item_group();
        let rows = group.map_or(s.draft.fields.len(), |g| s.draft.objects.items(g).len());
        let row = target.row.filter(|&i| i < rows);
        if row != target.row {
            return false;
        }
        let protected = group == Some(ItemGroup::Index)
            && s.driver == DriverKind::Sqlite
            && row.is_some_and(|i| {
                !s.draft.objects.items(ItemGroup::Index)[i].sqlite_index_editable()
            });
        if cmd == Copy {
            return row.is_some() && !protected;
        }
        if !writable {
            return false;
        }
        let fields = group.is_none();
        let orderable = !s.saved_table() || s.driver == DriverKind::Mysql;
        let triggers = group == Some(ItemGroup::Trigger) && s.driver == DriverKind::Mysql;
        let field = row.filter(|_| fields).map(|i| &s.draft.fields[i]);
        match cmd {
            Copy => unreachable!(),
            Paste => clip.is_some_and(|c| c.driver == s.driver && c.row.group() == group),
            Add => true,
            Insert => row.is_some() && (fields && orderable || triggers),
            Duplicate => field.is_some(),
            Delete => row.is_some() && !protected && (!fields || s.removable_field(row)),
            ToggleKey | Ascending | Descending => field.is_some_and(|f| {
                (s.driver != DriverKind::Sqlite || f.generated.is_none())
                    && (cmd != Descending
                        || s.driver == DriverKind::Mysql
                            && object_editor::supports_index_order(
                                &self.connections[self.index().unwrap()].description,
                                &s.draft.objects.options.engine,
                            ))
            }),
            Unkey => field.is_some_and(|f| f.key.is_some()),
            Up | Down => row.is_some_and(|i| {
                if triggers {
                    s.trigger_neighbor(i, cmd == Up).is_some()
                } else {
                    fields && orderable && if cmd == Up { i > 0 } else { i + 1 < rows }
                }
            }),
        }
    }
}

impl DatabaseActions<'_> {
    fn design_menu_command(
        &mut self,
        target: Target,
        cmd: Command,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        use Command::*;
        let clip = if cmd == Paste {
            DesignClipboard::read(cx)
        } else {
            None
        };
        if !self.database.design_command_enabled(target, cmd, clip) {
            return;
        }
        if cmd == Copy {
            let (_, s, _) = self.database.design_menu_sheet().unwrap();
            let row = s.row_copy(target.row.unwrap()).unwrap();
            let token = uuid::Uuid::new_v4().to_string();
            cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(
                row.name().to_owned(),
                &token,
            ));
            cx.set_global(DesignClipboard {
                token,
                driver: s.driver,
                row,
            });
            return;
        }
        let copied = clip.map(|c| c.row.clone());
        let Some(s) = self.database.active_sheet() else {
            return;
        };
        s.select_menu_row(target.row);
        let i = target.row.unwrap_or(0);
        if matches!(cmd, Paste | Duplicate) {
            let (at, kind) =
                s.insert_copy(copied.unwrap_or_else(|| s.row_copy(i).unwrap()), target.row);
            self.edit_design_cell(at, kind, window, cx);
        } else if let Some(g) = s.item_group() {
            match cmd {
                Add | Insert => {
                    let rows = s.draft.objects.items_mut(g);
                    let at = if cmd == Add { rows.len() } else { i };
                    let mut item = DesignItem::new(g);
                    if cmd == Insert {
                        item.qualifier.clone_from(&rows[i].qualifier);
                    }
                    rows.insert(at, item);
                    self.edit_design_cell(at, CellKind::Object(g, ItemCell::Name), window, cx);
                }
                Delete => {
                    let rows = s.draft.objects.items_mut(g);
                    rows.remove(i);
                    s.item_selection[g as usize] =
                        (!rows.is_empty()).then(|| i.min(rows.len() - 1));
                }
                Up | Down => {
                    let dest = s.trigger_neighbor(i, cmd == Up).unwrap();
                    s.draft.objects.items_mut(g).swap(i, dest);
                    s.item_selection[g as usize] = Some(dest);
                }
                _ => unreachable!(),
            }
        } else {
            match cmd {
                Ascending | Descending => s.set_key(i, cmd == Descending),
                Unkey => s.remove_key(i),
                ToggleKey if s.draft.fields[i].key.is_some() => s.remove_key(i),
                ToggleKey => s.set_key(i, false),
                Add | Insert => {
                    let at = if cmd == Add { s.draft.fields.len() } else { i };
                    s.draft.fields.insert(at, FieldDesign::for_driver(s.driver));
                    self.edit_design_cell(at, CellKind::Name, window, cx);
                }
                Delete => {
                    s.remove_key(i);
                    s.draft.fields.remove(i);
                    s.selected =
                        (!s.draft.fields.is_empty()).then(|| i.min(s.draft.fields.len() - 1));
                }
                Up | Down => {
                    let dest = if cmd == Up { i - 1 } else { i + 1 };
                    s.draft.fields.swap(i, dest);
                    s.selected = Some(dest);
                }
                _ => unreachable!(),
            }
        }
        cx.notify();
    }
}

impl DatabaseView<'_> {
    pub(super) fn design_row_menu(
        &self,
        row_element: impl ContextMenuExt + IntoElement + 'static,
        part: usize,
        row: Option<usize>,
        cx: &Context<Workbench>,
    ) -> AnyElement {
        use Command::*;
        if part > 4 {
            return row_element.into_any_element();
        }
        let Some((tab, _, _)) = self.database.design_menu_sheet() else {
            return row_element.into_any_element();
        };
        let target = Target { tab, part, row };
        let view = cx.entity().downgrade();
        row_element
            .context_menu(move |menu, window, cx| {
                let Some(workbench) = view.upgrade() else {
                    return menu;
                };
                let matches = workbench
                    .read(cx)
                    .database
                    .design_menu_sheet()
                    .is_some_and(|(id, s, _)| id == tab && s.part == part);
                if !matches {
                    return menu;
                }
                workbench.update(cx, |wb, cx| {
                    if let Some(s) = wb.database.active_sheet() {
                        s.select_menu_row(row);
                        cx.notify();
                    }
                });
                let wb = workbench.read(cx);
                let clip = DesignClipboard::read(cx);
                let item = |label: &str, cmd| {
                    target.item(
                        &view,
                        label,
                        cmd,
                        wb.database.design_command_enabled(target, cmd, clip),
                    )
                };
                let title = PARTS[part];
                let mut menu = menu
                    .item(item("复制", Copy))
                    .item(item("粘贴", Paste))
                    .separator()
                    .item(item(&format!("添加{title}"), Add));
                let triggers = part == 4
                    && wb.database.design_menu_sheet().unwrap().1.driver == DriverKind::Mysql;
                if part == 0 || triggers {
                    menu = menu.item(item(&format!("插入{title}"), Insert));
                }
                if part == 0 {
                    menu = menu.item(item("复制字段", Duplicate));
                }
                menu = menu.item(item(&format!("删除{title}"), Delete));
                let movement = (item("上移", Up), item("下移", Down));
                if part == 0 {
                    let keys = [
                        ("添加到主键 (升序)", Ascending),
                        ("添加到主键 (降序)", Descending),
                        ("从主键中移除", Unkey),
                    ]
                    .map(|(label, cmd)| {
                        (
                            label,
                            cmd,
                            wb.database.design_command_enabled(target, cmd, None),
                        )
                    });
                    let view = view.clone();
                    menu =
                        menu.separator()
                            .submenu(tr("主键"), window, cx, move |mut m, _, _| {
                                for (label, cmd, enabled) in keys {
                                    if cmd == Unkey {
                                        m = m.separator();
                                    }
                                    m = m.item(target.item(&view, label, cmd, enabled));
                                }
                                m
                            });
                }
                if part == 0 || triggers {
                    menu = menu.separator().item(movement.0).item(movement.1);
                }
                menu
            })
            .into_any_element()
    }
}
