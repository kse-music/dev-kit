-- Apply only to a fresh, disposable PostgreSQL test database.
-- These catalog views expose Kingbase-style names, while the permission
-- functions are available only in pg_catalog.
BEGIN;
CREATE SCHEMA sys_catalog;
CREATE VIEW sys_catalog.sys_database AS SELECT * FROM pg_catalog.pg_database;
CREATE VIEW sys_catalog.sys_namespace AS SELECT * FROM pg_catalog.pg_namespace;
CREATE VIEW sys_catalog.sys_depend AS SELECT * FROM pg_catalog.pg_depend;
CREATE VIEW sys_catalog.sys_extension AS SELECT * FROM pg_catalog.pg_extension;
GRANT USAGE ON SCHEMA sys_catalog TO PUBLIC;
GRANT SELECT ON ALL TABLES IN SCHEMA sys_catalog TO PUBLIC;
COMMIT;
