use super::super::test_support::choose_connection_menu;
use super::super::{
    ConnectionConfig, ConnectionProfile, DatabaseConnection, ServerConfig, SqliteConfig,
};
use crate::ui::{Tool, test_support::Harness};
use devkit::database::ROW_LIMIT;
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};
use std::{
    env, thread,
    time::{Duration, Instant},
};

const SYNTHETIC_ROWS: u64 = 50_000;
const SQLITE_QUERY: &str = "
    WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM ids WHERE n < 50000)
    SELECT n, printf('%0128d', n) AS payload,
           CASE WHEN n = 4096 THEN (
               WITH RECURSIVE work(i) AS (
                   VALUES(1) UNION ALL SELECT i + 1 FROM work WHERE i < 2000000
               )
               SELECT sum(i) FROM work
           ) ELSE 0 END AS computed
    FROM ids";

fn fixture(cx: &mut TestAppContext, backend: &str, command: &str) -> (Harness, usize) {
    let h = Harness::new(cx, Tool::Base64, "");
    let (config, password) = if backend == "sqlite" {
        let path = h.directory.path().join("result-preview.sqlite");
        rusqlite::Connection::open(&path).unwrap();
        (
            ConnectionConfig::Sqlite(SqliteConfig { path }),
            String::new(),
        )
    } else {
        let server = ServerConfig {
            host: "127.0.0.1".into(),
            port: env::var("DEVKIT_TEST_RESULT_PORT")
                .unwrap()
                .parse()
                .unwrap(),
            user: "devkit_preview".into(),
            database: "devkit_preview".into(),
            tls: false,
        };
        let config = match backend {
            "postgres" => ConnectionConfig::postgres(server),
            "mariadb" => ConnectionConfig::mariadb(server),
            _ => panic!("unsupported synthetic database"),
        };
        (config, env::var("DEVKIT_TEST_RESULT_PASSWORD").unwrap())
    };
    let database = config.database();
    h.update(cx, |view, window, cx| {
        let mut connection = DatabaseConnection::new(
            ConnectionProfile {
                id: "result-preview".into(),
                name: "Synthetic result preview".into(),
                group: None,
                command: String::new(),
                config,
            },
            window,
            cx,
        );
        connection.password = password;
        view.database.connections.push(connection);
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let query = h.update(cx, |view, window, cx| {
        assert!(
            view.database.connections[0].main.connected,
            "{}",
            view.database.connections[0].main.message
        );
        view.database_actions()
            .open_query_text(
                "result-preview",
                &database,
                None,
                command.into(),
                window,
                cx,
            )
            .unwrap()
    });
    h.settle(cx);
    (h, query)
}

fn start(h: &Harness, cx: &mut TestAppContext) -> Instant {
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        let started = Instant::now();
        window.click("database-execute", cx);
        started
    })
    .unwrap()
}

fn synthetic_sql(backend: &str) -> &'static str {
    match backend {
        "sqlite" => SQLITE_QUERY,
        "postgres" => {
            "
            SELECT n, repeat('x', 128) AS payload,
                   pg_sleep(CASE WHEN n = 4096 THEN 0.8 ELSE 0 END) AS delay
            FROM generate_series(1, 50000) AS numbers(n)"
        }
        "mariadb" => {
            "
            SELECT seq AS n, repeat('x', 128) AS payload,
                   SLEEP(IF(seq = 4096, 0.8, 0)) AS delay
            FROM seq_1_to_50000"
        }
        _ => panic!("unsupported synthetic database"),
    }
}

#[gpui_kit::test]
#[ignore = "synthetic result display benchmark"]
fn sql_large_result_latency(cx: &mut TestAppContext) {
    let backend = env::var("DEVKIT_TEST_RESULT_BACKEND").unwrap_or_else(|_| "sqlite".into());
    let sql = synthetic_sql(&backend);
    let (h, query) = fixture(cx, &backend, sql);
    let started = start(&h, cx);
    let mut first = None;
    let (total, server) = loop {
        cx.run_until_parked();
        let (has_rows, done) = h.update(cx, |view, _, cx| {
            let pane = &view.database.connections[0].query_tabs[&query];
            let has_rows = !pane.grid.read(cx).delegate().data.rows.is_empty();
            if pane.busy {
                return (has_rows, None);
            }
            assert!(pane.execution.error.is_none(), "{}", pane.message);
            assert!(!pane.execution.cancelled);
            assert_eq!(pane.execution.results.len(), 1);
            let result = &pane.execution.results[0];
            assert_eq!(result.row_count, SYNTHETIC_ROWS);
            assert_eq!(result.rows.len(), ROW_LIMIT);
            assert!(result.truncated());
            (has_rows, Some(pane.execution.elapsed))
        });
        if (has_rows && first.is_none()) || done.is_some() {
            cx.update_window(h.window.into(), |_, window, cx| {
                window.render_frame(cx);
                if first.is_none()
                    && window
                        .try_find("database-query-grid")
                        .is_some_and(|grid| grid.visible())
                {
                    first = Some(started.elapsed());
                }
            })
            .unwrap();
        }
        if let Some(worker) = done {
            break (started.elapsed(), worker);
        }
        assert!(started.elapsed() < Duration::from_secs(29));
        thread::sleep(Duration::from_millis(2));
    };
    println!(
        "{backend}: first={:.2} ms, total={:.2} ms, worker={:.2} ms, rows={SYNTHETIC_ROWS}",
        first.unwrap().as_secs_f64() * 1000.0,
        total.as_secs_f64() * 1000.0,
        server.as_secs_f64() * 1000.0,
    );
}

fn await_preview(h: &Harness, cx: &mut TestAppContext, query: usize, started: Instant) {
    loop {
        cx.run_until_parked();
        let preview = h.update(cx, |view, _, cx| {
            let pane = &view.database.connections[0].query_tabs[&query];
            assert!(
                pane.busy,
                "query finished before showing a preview: {}",
                pane.message
            );
            if let Some(rows) = pane.query_report.as_ref().unwrap().preview_rows {
                let data = &pane.grid.read(cx).delegate().data;
                assert_eq!(rows, 64);
                assert_eq!(data.rows.len(), rows);
                assert!(pane.execution.results.is_empty());
                assert_eq!(data.rows[0][0].text(), "1");
                true
            } else {
                false
            }
        });
        if preview {
            cx.update_window(h.window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert!(window.find("database-query-grid").visible());
                assert!(window.find("database-query-preview-status").visible());
            })
            .unwrap();
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(2));
    }
}

#[gpui_kit::test]
fn sql_preview_preserves_multi_statement_results_and_cancel(cx: &mut TestAppContext) {
    let backend = env::var("DEVKIT_TEST_RESULT_BACKEND").unwrap_or_else(|_| "sqlite".into());
    let large = synthetic_sql(&backend);
    let command = format!(
        "CREATE TEMPORARY TABLE preview_counts (n INTEGER);
         INSERT INTO preview_counts VALUES (10), (20);
         {large};
         SELECT COUNT(*) AS total FROM preview_counts;"
    );
    let (h, query) = fixture(cx, &backend, &command);
    let started = start(&h, cx);
    await_preview(&h, cx, query, started);
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert!(pane.execution.error.is_none(), "{}", pane.message);
        assert!(pane.query_report.as_ref().unwrap().preview_rows.is_none());
        assert!(window.try_find("database-result-preview").is_none());
        let results = &pane.execution.results;
        assert_eq!(results.len(), 4);
        assert_eq!(results[0].affected_rows, Some(0));
        assert_eq!(results[1].affected_rows, Some(2));
        assert_eq!(results[2].row_count, SYNTHETIC_ROWS);
        assert_eq!(results[2].rows.len(), ROW_LIMIT);
        assert!(results[2].truncated());
        assert_eq!(results[3].rows[0][0].text(), "2");
        assert_eq!(pane.selected_result, Some(3));
        assert_eq!(pane.grid.read(cx).delegate().data.rows[0][0].text(), "2");
    });

    let slow = match backend.as_str() {
        "sqlite" => large.replace("2000000", "50000000"),
        _ => large.replace("0.8", "10.0"),
    };
    let edit = |cx: &mut TestAppContext, sql: String| {
        h.update(cx, |view, window, cx| {
            let pane = &view.database.connections[0].query_tabs[&query];
            pane.editor
                .update(cx, |editor, cx| editor.set_value(sql, window, cx));
        });
    };
    edit(
        cx,
        format!("SELECT 'done' AS completed; {slow}; INSERT INTO preview_counts VALUES (30);"),
    );
    let started = start(&h, cx);
    await_preview(&h, cx, query, started);
    h.click(cx, "database-cancel");
    h.update(cx, |view, window, _| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert!(pane.execution.cancelled, "{}", pane.message);
        assert!(pane.execution.elapsed < Duration::from_secs(5));
        assert!(!pane.execution.disconnected);
        assert!(pane.query_report.as_ref().unwrap().preview_rows.is_none());
        assert!(window.try_find("database-query-preview-status").is_none());
        assert_eq!(pane.execution.results.len(), 1);
        assert_eq!(pane.execution.results[0].rows[0][0].text(), "done");
    });
    edit(cx, "SELECT COUNT(*) FROM preview_counts".into());
    h.click(cx, "database-execute");
    h.update(cx, |view, _, _| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert!(pane.execution.error.is_none(), "{}", pane.message);
        assert!(!pane.execution.cancelled);
        assert_eq!(pane.execution.results[0].rows[0][0].text(), "2");
    });
}
