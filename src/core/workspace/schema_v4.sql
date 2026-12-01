CREATE TABLE db_object_widths (
    connection_id TEXT PRIMARY KEY NOT NULL REFERENCES db_connections(id) DEFERRABLE INITIALLY DEFERRED,
    widths TEXT NOT NULL
);
