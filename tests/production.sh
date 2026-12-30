#!/usr/bin/env bash
# Disposable GitHub-hosted runner only. No developer database or Docker project.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted && $RUNNER_OS == Linux ]]
umask 077
tmp=$(mktemp -d "$RUNNER_TEMP/remotedesk.XXXXXXXX")
export PATH="/usr/lib/postgresql/16/bin:$PATH"
cleanup() {
    if [[ -f $tmp/nginx.pid ]]; then sudo nginx -p "$tmp" -c "$tmp/nginx.conf" -s quit; fi
    if [[ -n ${pid:-} ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" || true; fi
    if [[ -f $tmp/db/postmaster.pid ]]; then pg_ctl -D "$tmp/db" -m fast -w stop; fi
    # The runner disposes of the private cluster under RUNNER_TEMP at job end.
    rm -f -- "$tmp"/{identity,privkey.pem,pgpass,login,headers,turnserver.conf,app/db-password,app/turn-secret,owner/db-password}
}
trap cleanup EXIT
archives=(target/packages/RemoteDesk-linux-amd64-"$GITHUB_SHA"-*.tar.gz)
[[ ${#archives[@]} == 1 && -s ${archives[0]} ]]
tar -xzf "${archives[0]}" -C "$tmp"
cd "$tmp"
sha256sum --check --quiet SHA256SUMS
jq -e --arg ref "$GITHUB_SHA" '.commit==$ref and .candidate==false' build.json >/dev/null
ops=$tmp/ops
mkdir app owner backups
openssl req -nodes -newkey rsa:2048 -x509 -days 1 -subj /CN=desk.example.org \
    -addext subjectAltName=DNS:desk.example.org,IP:127.0.0.1 \
    -keyout privkey.pem -out fullchain.pem 2>/dev/null
export PGPORT=25432 PGDATABASE=remotedesk PGHOST="$tmp"
initdb -D db --auth-local=trust --auth-host=scram-sha-256 --no-sync >/dev/null
pg_ctl -D db -o "-k $tmp -p $PGPORT -h 127.0.0.1 -c ssl=on -c ssl_cert_file=$tmp/fullchain.pem -c ssl_key_file=$tmp/privkey.pem" -l pg.log -w start
createdb remotedesk
psql -X -q -f "$ops/roles.sql"
createdb -O remotedesk_owner remotedesk_restore_ci
for role in owner app backup; do
    secret=$(openssl rand -hex 32)
    printf 'ALTER ROLE remotedesk_%s PASSWORD %s;\n' "$role" "'$secret'" | psql -X -q -v ON_ERROR_STOP=1
    printf '127.0.0.1:%s:*:remotedesk_%s:%s\n' "$PGPORT" "$role" "$secret" >> pgpass
    if [[ $role != backup ]]; then printf '%s\n' "$secret" > "$role/db-password"; fi
    unset secret
done
openssl rand -hex 32 > app/turn-secret
python3 "$ops/render-turn.py" relay.example.org 1.1.1.1 app/turn-secret turnserver.conf
grep -qx use-auth-secret turnserver.conf
grep -qx total-quota=128 turnserver.conf
export PGHOST=127.0.0.1 PGUSER=remotedesk_owner PGSSLMODE=verify-full PGSSLROOTCERT="$tmp/fullchain.pem"
export REMOTEDESK_MODE=production REMOTEDESK_HTTPS_ORIGIN=https://desk.example.org
export REMOTEDESK_TURN_URLS=turn:relay.example.org:3478?transport=udp
export CREDENTIALS_DIRECTORY="$tmp/owner"
./server migrate
./server migrate
PGPASSFILE="$tmp/pgpass" psql -X -q -f "$ops/privileges.sql"
printf '{"email":"fixture@example.test","password":"%s"}' "$(openssl rand -hex 24)" > login
./server create-account < login
export PGUSER=remotedesk_app CREDENTIALS_DIRECTORY="$tmp/app"
if ./server migrate; then exit 1; fi
if timeout 8 env PGSSLMODE=disable ./server 2>/dev/null; then exit 1; else [[ $? == 1 ]]; fi
./server >server.log 2>&1 &
pid=$!
for attempt in {1..30}; do
    if ./server healthcheck 2>/dev/null; then break; fi
    kill -0 "$pid"
    sleep 1
done
./server healthcheck
cat > nginx.conf <<EOF
user $(id -un) $(id -gn);
pid $tmp/nginx.pid;
error_log $tmp/nginx-errors.log;
events {}
http {
    include /etc/nginx/mime.types;
EOF
sed -e "s|/opt/remotedesk/current|$tmp|g;s|/etc/remotedesk/tls|$tmp|g;s|/var/log/nginx|$tmp|g;s|listen 443|listen 127.0.0.1:443|" "$ops/nginx.conf" >> nginx.conf
echo '}' >> nginx.conf
sudo nginx -t -p "$tmp" -c "$tmp/nginx.conf"
sudo nginx -p "$tmp" -c "$tmp/nginx.conf"
export CURL_CA_BUNDLE="$tmp/fullchain.pem"
bash "$ops/probe.sh" --loopback
post() {
    curl -q -sS --max-time 5 --noproxy '*' --resolve desk.example.org:443:127.0.0.1 \
        -D headers -o /dev/null -w '%{http_code}' -H "Origin: $2" \
        -H 'Content-Type: application/json' -H 'X-RemoteDesk-Request: 1' \
        --data-binary @login "$REMOTEDESK_HTTPS_ORIGIN/api/v1/auth/$1"
}
[[ $(post register "$REMOTEDESK_HTTPS_ORIGIN") == 404 ]]
[[ $(post login https://other.example.org) == 403 ]]
[[ $(post login "$REMOTEDESK_HTTPS_ORIGIN") == 200 ]]
grep -Eqi '^set-cookie: .*HttpOnly; Secure; SameSite=Strict' headers
rm -f headers login
export PGPASSFILE="$tmp/pgpass" AGE_IDENTITY="$tmp/identity" AGE_RECIPIENTS="$tmp/recipients"
age-keygen -o "$AGE_IDENTITY" 2>/dev/null
age-keygen -y "$AGE_IDENTITY" > "$AGE_RECIPIENTS"
PGUSER=remotedesk_backup bash "$ops/backup.sh" backups
export PGUSER=remotedesk_owner
if bash "$ops/restore.sh" backups/*.age; then exit 1; fi
export PGDATABASE=remotedesk_restore_ci
bash "$ops/restore.sh" backups/*.age
[[ $(psql -X -Atc 'SELECT count(*) FROM auth_sessions WHERE revoked_at IS NOT NULL') == 1 ]]
if bash "$ops/restore.sh" backups/*.age; then exit 1; fi
psql -X -q -f "$ops/privileges.sql"
echo "Production TLS, restricted login, export and isolated restore passed"
