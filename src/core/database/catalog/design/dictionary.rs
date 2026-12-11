use super::{DesignItem, ItemGroup, TableObjects, cell};
use crate::database::{DriverKind, ResultSet, catalog::quote_identifier};

pub(in crate::database) fn objects(
    indexes: ResultSet,
    cons: ResultSet,
    triggers: ResultSet,
) -> TableObjects {
    let mut objects = TableObjects::default();
    let quote = |name: &str| quote_identifier(DriverKind::Oracle, name);
    for group in indexes.rows.chunk_by(|a, b| a[0] == b[0]) {
        let row = &group[0];
        let keys = group
            .iter()
            .map(|r| {
                format!(
                    "{}{}",
                    quote(&cell(r, 2)),
                    if cell(r, 3) == "DESC" { " DESC" } else { "" }
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        objects
            .items_mut(ItemGroup::Index)
            .push(DesignItem::existing(
                cell(row, 0),
                if cell(row, 1) == "UNIQUE" {
                    "UNIQUE"
                } else {
                    "INDEX"
                },
                &keys,
                "",
            ));
    }
    for group in cons.rows.chunk_by(|a, b| a[0] == b[0]) {
        let row = &group[0];
        let keys = |i| {
            group
                .iter()
                .map(|r| quote(&cell(r, i)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (kind, item) = match cell(row, 1).as_str() {
            "C" => (
                ItemGroup::Check,
                DesignItem::existing(cell(row, 0), "", &cell(row, 2), ""),
            ),
            "U" => (
                ItemGroup::Index,
                DesignItem::existing(cell(row, 0), "UNIQUE CONSTRAINT", &keys(3), ""),
            ),
            _ => {
                let mut item = DesignItem::existing(cell(row, 0), &keys(3), &keys(6), "");
                item.referenced_schema = cell(row, 4);
                item.referenced_table = cell(row, 5);
                item.on_delete = cell(row, 7);
                (ItemGroup::ForeignKey, item)
            }
        };
        objects.items_mut(kind).push(item);
    }
    for row in &triggers.rows {
        let timing = cell(row, 1);
        let event = cell(row, 2);
        let qualifier = format!(
            "{} {event}",
            timing
                .split(" EACH ROW")
                .next()
                .unwrap_or(&timing)
                .trim_end_matches(" STATEMENT")
        );
        let rules = if timing.contains("EACH ROW") {
            "FOR EACH ROW"
        } else {
            ""
        };
        objects
            .items_mut(ItemGroup::Trigger)
            .push(DesignItem::existing(
                cell(row, 0),
                &qualifier,
                &cell(row, 3),
                rules,
            ));
    }
    objects
}
