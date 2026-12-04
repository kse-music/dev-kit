-- Retained in schema version 8 for importing tool drafts from older versions.
CREATE TABLE tool_tabs (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, tool TEXT NOT NULL,
    input TEXT NOT NULL, secondary TEXT NOT NULL, options TEXT NOT NULL, comparison_cleared INTEGER NOT NULL
);
CREATE TABLE tool_memory (
    tool TEXT PRIMARY KEY NOT NULL, last_closed TEXT, editor_sizes TEXT, diff_sizes TEXT
);
CREATE TABLE workspace_state (
    id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL DEFAULT 0,
    module TEXT NOT NULL, active_tab TEXT REFERENCES tool_tabs(id) DEFERRABLE INITIALLY DEFERRED,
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
