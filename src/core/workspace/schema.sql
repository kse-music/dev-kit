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
CREATE TABLE api_environments (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, name TEXT NOT NULL, variables TEXT NOT NULL
);
CREATE TABLE api_requests (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL,
    parent TEXT NOT NULL REFERENCES api_containers(id) DEFERRABLE INITIALLY DEFERRED,
    definition BLOB NOT NULL
);
CREATE TABLE api_request_outputs (
    request_id TEXT PRIMARY KEY NOT NULL REFERENCES api_requests(id) ON DELETE CASCADE,
    output BLOB NOT NULL
);
CREATE TABLE api_open_tabs (
    request_id TEXT PRIMARY KEY NOT NULL REFERENCES api_requests(id) DEFERRABLE INITIALLY DEFERRED,
    position INTEGER NOT NULL
);
CREATE TABLE api_history (
    id TEXT PRIMARY KEY NOT NULL, position INTEGER NOT NULL, timestamp TEXT NOT NULL,
    request_id TEXT NOT NULL, summary TEXT NOT NULL,
    status INTEGER, duration_ms INTEGER NOT NULL, outcome TEXT NOT NULL,
    -- Discard fractional seconds before conversion to keep entries on their execution date.
    execution_second INTEGER GENERATED ALWAYS AS (
        unixepoch(substr(timestamp, 1, 19) ||
            CASE WHEN substr(timestamp, -1) = 'Z' THEN 'Z' ELSE substr(timestamp, -6) END)
    ) VIRTUAL
);
CREATE INDEX api_history_position ON api_history(position, id);
CREATE INDEX api_history_execution_second ON api_history(execution_second);
CREATE TABLE api_history_snapshots (
    history_id TEXT PRIMARY KEY NOT NULL REFERENCES api_history(id) DEFERRABLE INITIALLY DEFERRED,
    snapshot BLOB NOT NULL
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
