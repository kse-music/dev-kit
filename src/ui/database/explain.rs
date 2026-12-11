use super::*;
use chrono::{DateTime, Local};
use serde_json::{Value, json};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum QueryReportPage {
    #[default]
    Messages,
    Summary,
    Preview,
    Results,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PlanView {
    #[default]
    Visual,
    Json,
    Grid,
    Statistics,
    Info,
}

pub(super) struct QueryReport {
    pub page: QueryReportPage,
    pub explain: bool,
    pub started: DateTime<Local>,
    pub finished: Option<DateTime<Local>>,
    pub connection: String,
    pub database: String,
    pub command: String,
    pub plan: Option<ExplainPlan>,
    pub preview_rows: Option<usize>,
}

impl QueryReport {
    pub fn new(explain: bool, connection: String, database: String, command: String) -> Self {
        Self {
            page: QueryReportPage::Messages,
            explain,
            started: Local::now(),
            finished: None,
            connection,
            database,
            command,
            plan: None,
            preview_rows: None,
        }
    }
}

pub(super) struct ExplainPlan {
    pub view: PlanView,
    pub selected_node: usize,
    pub zoom: u16,
    pub json: Option<Entity<EditorState>>,
    pub json_error: Option<String>,
    pub nodes: Vec<PlanNode>,
    pub grid: ResultSet,
    pub truncated: bool,
}

pub(super) struct PlanNode {
    pub depth: usize,
    pub parent: Option<usize>,
    pub operation: String,
    pub object: Option<String>,
    pub index: Option<String>,
    pub rows: Option<String>,
    pub cost: Option<f64>,
    pub local_cost: Option<f64>,
}

impl ExplainPlan {
    pub fn from_execution(
        kind: DriverKind,
        execution: &Execution,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Self> {
        let native_grid = execution.results.last()?;
        let raw = match kind {
            DriverKind::Mysql => execution.plan_json.clone(),
            DriverKind::Postgres | DriverKind::Mongodb => {
                Some(Ok(native_grid.rows.first()?.first()?.text()))
            }
            DriverKind::Sqlite | DriverKind::Dameng => None,
            _ => return None,
        };
        let decoded = match raw {
            Some(json) => json
                .and_then(|text| serde_json::from_str(&text).map_err(|error| format!("{error:#}"))),
            None => Ok(grid_json(native_grid)),
        };
        let mut nodes = Vec::new();
        if let Ok(value) = &decoded {
            collect_nodes(kind, "", value, 0, None, &mut nodes);
        }
        if nodes.is_empty() {
            nodes = grid_nodes(kind, native_grid);
        }
        let truncated = nodes.len() > devkit::database::ROW_LIMIT || native_grid.truncated();
        nodes.truncate(devkit::database::ROW_LIMIT);
        let grid = match kind {
            DriverKind::Mysql | DriverKind::Sqlite | DriverKind::Dameng => native_grid.clone(),
            _ => nodes_grid(&nodes),
        };
        let (json, json_error) = match decoded.and_then(|value| {
            serde_json::to_string_pretty(&value).map_err(|error| format!("{error:#}"))
        }) {
            Ok(text) => (
                Some(cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language("json")
                        .line_number(true)
                        .soft_wrap(true)
                        .default_value(text)
                })),
                None,
            ),
            Err(error) => (None, Some(error)),
        };
        Some(Self {
            view: PlanView::Visual,
            selected_node: 0,
            zoom: 100,
            json,
            json_error,
            nodes,
            grid,
            truncated,
        })
    }
}

fn grid_json(grid: &ResultSet) -> Value {
    json!({
        "columns": grid.columns,
        "rows": grid.rows.iter().map(|row| row.iter().map(|cell| match cell {
            Cell::Null => Value::Null,
            _ => json!(cell.text()),
        }).collect::<Vec<_>>()).collect::<Vec<_>>(),
        "row_count": grid.row_count,
    })
}

fn nodes_grid(nodes: &[PlanNode]) -> ResultSet {
    let rows: Vec<_> = nodes
        .iter()
        .map(|node| {
            let optional = |value: Option<String>| value.map(Cell::Text).unwrap_or(Cell::Null);
            vec![
                Cell::Text(node.depth.to_string()),
                Cell::Text(node.operation.clone()),
                optional(node.object.clone()),
                optional(node.index.clone()),
                optional(node.rows.clone()),
                optional(node.cost.map(|cost| cost.to_string())),
            ]
        })
        .collect();
    ResultSet {
        columns: ["level", "operation", "object", "index", "rows", "cost"]
            .map(str::to_owned)
            .to_vec(),
        row_count: rows.len() as u64,
        rows,
        ..Default::default()
    }
}

fn field(value: &Value, name: &str) -> Option<String> {
    match value.get(name)? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn cost(value: &Value, name: &str) -> Option<f64> {
    field(value, name)?
        .parse::<f64>()
        .ok()
        .filter(|cost| cost.is_finite() && *cost >= 0.)
}

fn collect_nodes(
    kind: DriverKind,
    key: &str,
    value: &Value,
    depth: usize,
    parent: Option<usize>,
    nodes: &mut Vec<PlanNode>,
) {
    if nodes.len() > devkit::database::ROW_LIMIT {
        return;
    }
    if let Some(array) = value.as_array() {
        let (key, depth, parent) = if kind == DriverKind::Mysql && key == "nested_loop" {
            let index = nodes.len();
            nodes.push(PlanNode {
                depth,
                parent,
                operation: key.into(),
                object: None,
                index: None,
                rows: None,
                cost: None,
                local_cost: None,
            });
            ("", depth + 1, Some(index))
        } else {
            (key, depth, parent)
        };
        for value in array {
            collect_nodes(kind, key, value, depth, parent, nodes);
        }
        return;
    }
    let node = match kind {
        DriverKind::Mysql => {
            let object = field(value, "table_name");
            let costs = &value["cost_info"];
            let operation = field(value, "access_type").or_else(|| {
                matches!(
                    key,
                    "query_block"
                        | "nested_loop"
                        | "ordering_operation"
                        | "grouping_operation"
                        | "duplicates_removal"
                        | "union_result"
                        | "materialized_from_subquery"
                        | "filesort"
                        | "temporary_table"
                        | "block-nl-join"
                        | "window_functions_computation"
                )
                .then(|| key.to_owned())
            });
            operation
                .or_else(|| object.as_ref().map(|_| "table".into()))
                .map(|operation| PlanNode {
                    depth,
                    parent,
                    operation,
                    object,
                    index: field(value, "key"),
                    rows: field(value, "rows_examined_per_scan").or_else(|| field(value, "rows")),
                    cost: cost(costs, "query_cost").or_else(|| cost(costs, "prefix_cost")),
                    local_cost: cost(costs, "read_cost")
                        .zip(cost(costs, "eval_cost"))
                        .map(|(read, eval)| read + eval)
                        .filter(|sum| sum.is_finite()),
                })
        }
        DriverKind::Postgres => field(value, "Node Type").map(|operation| PlanNode {
            depth,
            parent,
            operation,
            object: field(value, "Relation Name"),
            index: field(value, "Index Name"),
            rows: field(value, "Plan Rows"),
            cost: cost(value, "Total Cost"),
            local_cost: None,
        }),
        DriverKind::Mongodb => field(value, "stage")
            .or_else(|| key.starts_with('$').then(|| key.to_owned()))
            .map(|operation| PlanNode {
                depth,
                parent,
                operation,
                object: field(value, "collection").or_else(|| field(value, "namespace")),
                index: field(value, "indexName"),
                rows: field(value, "estimatedCardinality"),
                cost: cost(value, "estimatedCost"),
                local_cost: None,
            }),
        _ => None,
    };
    let next_depth = depth + usize::from(node.is_some());
    let parent = if let Some(node) = node {
        let index = nodes.len();
        nodes.push(node);
        Some(index)
    } else {
        parent
    };
    for (name, child) in value.as_object().into_iter().flatten() {
        if kind == DriverKind::Mongodb {
            let input = matches!(
                name.as_str(),
                "queryPlanner"
                    | "winningPlan"
                    | "queryPlan"
                    | "inputStage"
                    | "inputStages"
                    | "innerStage"
                    | "outerStage"
                    | "thenStage"
                    | "elseStage"
                    | "children"
                    | "child"
                    | "shards"
                    | "stages"
            );
            if !input && !(key == "stages" && name.starts_with('$')) && key != "shards" {
                continue;
            }
        }
        collect_nodes(kind, name, child, next_depth, parent, nodes);
    }
}

fn grid_nodes(kind: DriverKind, grid: &ResultSet) -> Vec<PlanNode> {
    let column = |name| grid.columns.iter().position(|column| column == name);
    let read = |row: &[Cell], column: Option<usize>| {
        let cell = row.get(column?)?;
        (!matches!(cell, Cell::Null)).then(|| cell.text())
    };
    let (operation, object, index, rows) = if kind == DriverKind::Sqlite {
        (column("detail"), None, None, None)
    } else if kind == DriverKind::Dameng {
        (Some(0), None, None, None)
    } else {
        (
            column("type"),
            column("table"),
            column("key"),
            column("rows"),
        )
    };
    let mut indices = BTreeMap::new();
    let mut nodes: Vec<PlanNode> = Vec::new();
    for row in &grid.rows {
        let Some(operation) = read(row, operation) else {
            continue;
        };
        let parent: Option<usize> =
            read(row, column("parent")).and_then(|key| indices.get(&key).copied());
        let depth = parent.map_or(0, |parent| nodes[parent].depth + 1);
        if kind == DriverKind::Sqlite
            && let Some(id) = read(row, column("id"))
        {
            indices.insert(id, nodes.len());
        }
        let operation = if kind == DriverKind::Sqlite {
            operation
                .split_ascii_whitespace()
                .next()
                .unwrap_or(&operation)
                .to_owned()
        } else {
            operation
        };
        nodes.push(PlanNode {
            depth,
            parent,
            operation,
            object: read(row, object).or_else(|| read(row, column("detail"))),
            index: read(row, index),
            rows: read(row, rows),
            cost: None,
            local_cost: None,
        });
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::{DriverKind, collect_nodes, nodes_grid};
    use serde_json::json;

    #[test]
    fn explain_nodes_keep_join_depth_and_ignore_mongo_predicates_and_rejected_plans() {
        let mysql = json!({"query_block":{"nested_loop":[
            {"table":{"table_name":"items","access_type":"ALL","rows_examined_per_scan":6,
                "cost_info":{"read_cost":"0.25","eval_cost":"0.60","prefix_cost":"0.85"}}},
            {"table":{"table_name":"details","access_type":"eq_ref","key":"PRIMARY"}}
        ]}});
        let mut nodes = Vec::new();
        collect_nodes(DriverKind::Mysql, "", &mysql, 0, None, &mut nodes);
        assert_eq!(
            nodes.iter().map(|node| node.depth).collect::<Vec<_>>(),
            [0, 1, 2, 2]
        );
        assert_eq!(
            nodes.iter().map(|node| node.parent).collect::<Vec<_>>(),
            [None, Some(0), Some(1), Some(1)]
        );
        assert_eq!(nodes[1].operation, "nested_loop");
        assert_eq!(nodes[2].local_cost, Some(0.85));
        assert_eq!(nodes[3].index.as_deref(), Some("PRIMARY"));

        let mongo = json!({"stages":[{"$cursor":{"queryPlanner":{
            "winningPlan":{"stage":"FETCH","filter":{"$and":[{"stage":"user-field"}]},
                "inputStage":{"stage":"IXSCAN","indexName":"_id_"}},
            "rejectedPlans":[{"stage":"COLLSCAN"}]
        }}},{"$limit":5}]});
        let mut nodes = Vec::new();
        collect_nodes(DriverKind::Mongodb, "", &mongo, 0, None, &mut nodes);
        assert_eq!(
            nodes
                .iter()
                .map(|node| (node.depth, node.operation.as_str()))
                .collect::<Vec<_>>(),
            [(0, "$cursor"), (1, "FETCH"), (2, "IXSCAN"), (0, "$limit")]
        );
        assert_eq!(
            nodes.iter().map(|node| node.parent).collect::<Vec<_>>(),
            [None, Some(0), Some(1), None]
        );
        assert_eq!(nodes_grid(&nodes).rows[2][3].text(), "_id_");
    }
}
