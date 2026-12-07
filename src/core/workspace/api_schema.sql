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
