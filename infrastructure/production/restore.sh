#!/usr/bin/env bash
set -euo pipefail
umask 077
# Only an empty, dedicated, offline recovery database is eligible.
[[ $# == 1 && -s $1 && ${PGDATABASE:-} =~ ^remotedesk_restore_[a-z0-9_]+$ &&
   -n ${PGHOST:-} && ${PGUSER:-} == remotedesk_owner && ${PGSSLMODE:-} == verify-full &&
   -s ${PGSSLROOTCERT:-} && -s ${PGPASSFILE:-} && -s ${AGE_IDENTITY:-} ]] ||
    { echo "Expected isolated restore settings" >&2; exit 1; }
unset PGOPTIONS PGSERVICE PGSERVICEFILE PGPASSWORD
export PGCONNECT_TIMEOUT=5
sql=(psql -X -w -qAt -v ON_ERROR_STOP=1)
[[ $("${sql[@]}" -c 'SELECT current_database()') == "$PGDATABASE" ]]
[[ $("${sql[@]}" -c "SELECT NOT EXISTS
    (SELECT FROM pg_class WHERE relnamespace='public'::regnamespace)") == t ]]
# Restore only trusted operator-owned exports, with no original ACLs.
age -d -i "$AGE_IDENTITY" -- "$1" |
    pg_restore -w --exit-on-error --single-transaction --no-owner --no-acl -d "$PGDATABASE"
"${sql[@]}" <<'SQL'
BEGIN;
UPDATE auth_sessions SET revoked_at=now() WHERE revoked_at IS NULL;
UPDATE enrollments SET revoked_at=now() WHERE revoked_at IS NULL;
UPDATE connection_grants SET revoked_at=now() WHERE revoked_at IS NULL;
UPDATE devices SET revoked_at=now() WHERE revoked_at IS NULL;
COMMIT;
SQL
echo "Isolated restore complete. Access remains offline pending review."
