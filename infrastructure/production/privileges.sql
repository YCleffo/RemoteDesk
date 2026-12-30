\set ON_ERROR_STOP on
-- Apply as remotedesk_owner after migration or isolated restore.
BEGIN;
REVOKE ALL ON ALL TABLES IN SCHEMA public FROM PUBLIC, remotedesk_app, remotedesk_backup;
GRANT SELECT ON schema_migrations, accounts, auth_sessions, devices, connection_grants, enrollments
    TO remotedesk_app, remotedesk_backup;
-- SELECT ... FOR UPDATE at login needs UPDATE on at least one column.
GRANT UPDATE (created_at) ON accounts TO remotedesk_app;
GRANT INSERT, UPDATE ON auth_sessions, enrollments, devices, connection_grants TO remotedesk_app;
GRANT DELETE ON devices, connection_grants TO remotedesk_app;
COMMIT;
