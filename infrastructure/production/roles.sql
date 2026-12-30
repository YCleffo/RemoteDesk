\set ON_ERROR_STOP on
-- Run once as database administrator in an empty dedicated database.
BEGIN;
CREATE ROLE remotedesk_owner LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION;
CREATE ROLE remotedesk_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION;
CREATE ROLE remotedesk_backup LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION;
SELECT current_database() AS dbname \gset
REVOKE ALL ON DATABASE :"dbname" FROM PUBLIC;
GRANT CONNECT ON DATABASE :"dbname" TO remotedesk_owner, remotedesk_app, remotedesk_backup;
REVOKE ALL ON SCHEMA public FROM PUBLIC;
GRANT USAGE, CREATE ON SCHEMA public TO remotedesk_owner;
GRANT USAGE ON SCHEMA public TO remotedesk_app, remotedesk_backup;
COMMIT;
