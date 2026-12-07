-- Schema 9 and synthetic rows using the portable snapshot format written by DevKit 0.5.1.
PRAGMA user_version=9;
CREATE TABLE tool_memory (
    tool TEXT PRIMARY KEY NOT NULL, last_draft TEXT, editor_sizes TEXT, diff_sizes TEXT
);
CREATE TABLE protected_tool_drafts (
    tool TEXT PRIMARY KEY NOT NULL, ciphertext BLOB NOT NULL
);
CREATE TABLE workspace_state (
    id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL DEFAULT 0,
    module TEXT NOT NULL,
    dark INTEGER NOT NULL, follow_system_theme INTEGER NOT NULL, palette TEXT, language TEXT NOT NULL,
    sidebar_width INTEGER NOT NULL, font_scale INTEGER NOT NULL, window_width REAL, window_height REAL,
    shortcuts TEXT NOT NULL, database_sidebar_width INTEGER NOT NULL DEFAULT 248,
    api_sidebar_width INTEGER NOT NULL DEFAULT 248, es_index_details_width INTEGER NOT NULL DEFAULT 510,
    chat2db_width INTEGER NOT NULL DEFAULT 327, chat2db_model_id TEXT,
    CHECK ((window_width IS NULL) = (window_height IS NULL))
);
CREATE TABLE db_groups (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL, collapsed INTEGER NOT NULL
);
CREATE TABLE db_connections (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL,
    group_id TEXT REFERENCES db_groups(id) DEFERRABLE INITIALLY DEFERRED,
    config TEXT NOT NULL, command TEXT NOT NULL, password BLOB
);
CREATE TABLE db_state (
    id INTEGER PRIMARY KEY CHECK(id=1), sidebar_auto_hide INTEGER NOT NULL,
    active_connection TEXT REFERENCES db_connections(id) DEFERRABLE INITIALLY DEFERRED
);
CREATE TABLE db_queries (
    connection_id TEXT NOT NULL REFERENCES db_connections(id) DEFERRABLE INITIALLY DEFERRED,
    query_id INTEGER NOT NULL, position INTEGER NOT NULL, name TEXT, modified_at TEXT,
    database_name TEXT NOT NULL, schema_name TEXT, command TEXT NOT NULL,
    PRIMARY KEY(connection_id, query_id)
);
CREATE TABLE db_table_widths (
    connection_id TEXT NOT NULL REFERENCES db_connections(id) DEFERRABLE INITIALLY DEFERRED,
    database_name TEXT NOT NULL, schema_present INTEGER NOT NULL, schema_name TEXT NOT NULL, table_name TEXT NOT NULL,
    position INTEGER NOT NULL, widths TEXT NOT NULL, PRIMARY KEY(connection_id, database_name, schema_present, schema_name, table_name)
);
CREATE TABLE db_object_widths (
    connection_id TEXT PRIMARY KEY NOT NULL REFERENCES db_connections(id) DEFERRABLE INITIALLY DEFERRED,
    widths TEXT NOT NULL
);
CREATE TABLE api_containers (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL, kind TEXT NOT NULL,
    parent TEXT REFERENCES api_containers(id) DEFERRABLE INITIALLY DEFERRED, description TEXT NOT NULL
);
CREATE TABLE api_requests (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL,
    parent TEXT NOT NULL REFERENCES api_containers(id) DEFERRABLE INITIALLY DEFERRED,
    method TEXT NOT NULL, url TEXT NOT NULL, query TEXT NOT NULL, headers TEXT NOT NULL,
    body TEXT NOT NULL, assertions TEXT NOT NULL, cookies INTEGER NOT NULL
);
CREATE TABLE api_request_snapshots (
    request_id TEXT PRIMARY KEY NOT NULL REFERENCES api_requests(id) DEFERRABLE INITIALLY DEFERRED,
    ciphertext BLOB NOT NULL
);
CREATE TABLE api_environments (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL, variables TEXT NOT NULL
);
CREATE TABLE api_open_tabs (
    request_id TEXT PRIMARY KEY NOT NULL REFERENCES api_requests(id) DEFERRABLE INITIALLY DEFERRED,
    position INTEGER NOT NULL
);
CREATE TABLE api_history (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, timestamp TEXT NOT NULL, request TEXT NOT NULL,
    status INTEGER, duration_ms INTEGER NOT NULL, outcome TEXT NOT NULL
);
CREATE INDEX api_history_position ON api_history(position, id);
CREATE TABLE api_history_snapshots (
    history_id TEXT PRIMARY KEY NOT NULL REFERENCES api_history(id) DEFERRABLE INITIALLY DEFERRED,
    ciphertext BLOB NOT NULL
);
CREATE TABLE api_state (
    id INTEGER PRIMARY KEY CHECK(id=1),
    active_request TEXT REFERENCES api_requests(id) DEFERRABLE INITIALLY DEFERRED,
    active_environment TEXT REFERENCES api_environments(id) DEFERRABLE INITIALLY DEFERRED,
    settings TEXT NOT NULL, request_pane_height REAL, response_headers_width REAL
);
CREATE TABLE remote_models (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL, registered_at TEXT NOT NULL,
    config TEXT NOT NULL, protected_key BLOB
);
CREATE TABLE local_model_auth (
    id INTEGER PRIMARY KEY CHECK(id=1), codex INTEGER NOT NULL, claude INTEGER NOT NULL
);
CREATE INDEX api_history_execution_second ON api_history (
    unixepoch(substr(timestamp, 1, 19) ||
        CASE WHEN substr(timestamp, -1) = 'Z' THEN 'Z' ELSE substr(timestamp, -6) END)
);

INSERT INTO workspace_state (id, revision, module, dark, follow_system_theme, language, sidebar_width, font_scale, shortcuts)
VALUES (1, 42, 'Http', 0, 0, 'zh-CN', 248, 100, '{}');
INSERT INTO db_state VALUES (1, 1, NULL);
INSERT INTO local_model_auth VALUES (1, 0, 0);
INSERT INTO api_containers VALUES
    ('project', 0, 'Existing project', 'project', NULL, ''),
    ('service', 1, 'Existing service', 'service', 'project', '');
INSERT INTO api_environments VALUES ('env', 0, 'Existing environment', '[]');
INSERT INTO api_requests VALUES
    ('saved', 0, 'Indexed name', 'service', 'POST', 'https://example.test/saved', '[]', '[]', '{"kind":"none","text":"","fields":[],"secret":false}', '[]', 1),
    ('columns', 1, 'Legacy columns', 'project', 'GET', 'https://example.test/columns', '[]', '[]', '{"kind":"none","text":"","fields":[],"secret":false}', '[]', 0);
INSERT INTO api_open_tabs VALUES ('saved', 0), ('columns', 1);
INSERT INTO api_state VALUES (1, 'saved', 'env', '{"methods":["GET","POST"],"follow_redirects":false,"timeout_ms":30000,"response_view":"pretty"}', NULL, NULL);
INSERT INTO api_request_snapshots VALUES ('saved', CAST(
    CAST(X'4465764B69742F4150492F4A534F4E2F3100' AS TEXT) || '{"request":{"id":"saved","name":"Saved with output","parent":"service","method":"POST","url":"https://example.test/saved","path_params":[],"query":[],"headers":[],"body":{"kind":"binary","text":"","fields":[],"secret":false},"assertions":[]},"raw_headers":"X-Sample: synthetic","body_path":"synthetic.bin","binary_body":"AP8Q","form_paths":[],"output":{"response":{"status":201,"status_text":"Created","headers":[],"body":"c2F2ZWQtYm9keQ==","duration_ms":5,"url":"https://example.test/saved","sent_headers":[]},"verdicts":[],"error":null}}'
    AS BLOB));
INSERT INTO api_history VALUES
    ('history', 0, '2026-12-03T00:00:00+08:00', '{"id":"saved","summary":"RGV2S2l0L0FQSS9KU09OLzEAeyJuYW1lIjoiU2F2ZWQgd2l0aCBvdXRwdXQiLCJtZXRob2QiOiJQT1NUIiwicmVxdWVzdF91cmwiOiJodHRwczovL2V4YW1wbGUudGVzdC9zYXZlZCIsInJlc3BvbnNlX3VybCI6Imh0dHBzOi8vZXhhbXBsZS50ZXN0L3NhdmVkIn0="}', 201, 5, 'passed'),
    ('missing-detail', 1, '2026-12-02T23:59:59.999999999+08:00', '{"id":"saved","summary":"RGV2S2l0L0FQSS9KU09OLzEAeyJuYW1lIjoiU2F2ZWQgd2l0aCBvdXRwdXQiLCJtZXRob2QiOiJQT1NUIiwicmVxdWVzdF91cmwiOiJodHRwczovL2V4YW1wbGUudGVzdC9zYXZlZCIsInJlc3BvbnNlX3VybCI6Imh0dHBzOi8vZXhhbXBsZS50ZXN0L3NhdmVkIn0="}', NULL, 0, 'failed');
INSERT INTO api_history_snapshots SELECT 'history', ciphertext FROM api_request_snapshots WHERE request_id = 'saved';
