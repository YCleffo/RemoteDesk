#!/usr/bin/env bash
set -euo pipefail
umask 077
[[ $# == 1 && -d $1 && -n ${PGHOST:-} && -n ${PGDATABASE:-} &&
   ${PGUSER:-} == remotedesk_backup && ${PGSSLMODE:-} == verify-full &&
   -s ${PGSSLROOTCERT:-} && -s ${PGPASSFILE:-} && -s ${AGE_RECIPIENTS:-} ]] ||
    { echo "Backup configuration incomplete" >&2; exit 1; }
unset PGOPTIONS PGSERVICE PGSERVICEFILE PGPASSWORD
export PGCONNECT_TIMEOUT=5
tmp=$(mktemp -- "$1/.backup.XXXXXXXX")
trap 'rm -f -- "$tmp"' EXIT
# Never write an unencrypted export. Do not publish a partial pipeline.
pg_dump -w -Fc --no-owner --no-acl --lock-wait-timeout=5s |
    age -R "$AGE_RECIPIENTS" > "$tmp"
dest="$1/remotedesk-$(date -u +%Y%m%dT%H%M%SZ).dump.age"
ln -- "$tmp" "$dest"
echo "Encrypted database export complete"
