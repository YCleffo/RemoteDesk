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
    rm -f -- "$tmp"/{identity,privkey.pem,pgpass,login,headers,turnserver.conf,scaled.conf,app/db-password,app/turn-secret,owner/db-password}
}
trap cleanup EXIT
archives=(target/packages/RemoteDesk-linux-amd64-"$GITHUB_SHA"-*.tar.gz)
[[ ${#archives[@]} == 1 && -s ${archives[0]} ]]
mkdir "$tmp/release"
tar --same-permissions -xzf "${archives[0]}" -C "$tmp/release"
tmp="$tmp/release"
cd "$tmp"
[[ $(stat -c %a server) == 755 && $(stat -c %a web/index.html) == 644 ]]
[[ -z $(find . -perm /022 -print -quit) ]]
sha256sum --check --quiet SHA256SUMS
jq -e --arg ref "$GITHUB_SHA" '.commit==$ref and .candidate==false' build.json >/dev/null
ops=$tmp/ops
mkdir app owner backups
openssl req -nodes -newkey rsa:2048 -x509 -days 1 -subj /CN=desk.example.org \
    -addext subjectAltName=DNS:desk.example.org,IP:127.0.0.1 \
    -keyout privkey.pem -out fullchain.pem 2>/dev/null
export PGPORT=25432 PGDATABASE=remotedesk PGHOST="$tmp"
initdb -D db --auth-local=trust --auth-host=scram-sha-256 --no-sync >/dev/null
start_db() {
    pg_ctl -D db -o "-k $tmp -p $PGPORT -h 127.0.0.1 -c ssl=on -c ssl_cert_file=$tmp/fullchain.pem -c ssl_key_file=$tmp/privkey.pem" -l pg.log -w start
}
start_db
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
grep -qx max-port=49359 turnserver.conf
grep -qx bps-capacity=64000000 turnserver.conf
if python3 "$ops/render-turn.py" relay.example.org 1.1.1.1 app/turn-secret scaled.conf --allocations 201 2>/dev/null; then exit 1; fi
python3 "$ops/render-turn.py" relay.example.org 1.1.1.1 app/turn-secret scaled.conf --allocations 512 --relay-max-port 49799 --capacity-mbps 800
grep -qx total-quota=512 scaled.conf
grep -qx max-port=49799 scaled.conf
grep -qx bps-capacity=100000000 scaled.conf
rm -f scaled.conf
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
# Keep the last working installation available across an atomic switch.
mkdir -p releases/good releases/incomplete/web
ln -s "$tmp/web" releases/good/web
ln WEB-NOTICES.txt releases/good/
ln server releases/good/
ln server releases/incomplete/
activate() {
    ln -s "releases/$1" next
    mv -Tf next current
    ./current/server >server.log 2>&1 &
    pid=$!
    for attempt in {1..30}; do
        if ./current/server healthcheck 2>/dev/null; then return 0; fi
        kill -0 "$pid"
        sleep 1
    done
    return 1
}
stop_api() {
    kill -TERM "$pid"
    wait "$pid"
    unset pid
}
activate good
sed "s|/opt/remotedesk/current/server|$tmp/server|" "$ops/remotedesk.service" > remotedesk.service
systemd-analyze verify "$tmp/remotedesk.service" "$ops"/remotedesk-*.{timer,service}
cat > nginx.conf <<EOF
user $(id -un) $(id -gn);
pid $tmp/nginx.pid;
error_log $tmp/nginx-errors.log;
events {}
http {
    include /etc/nginx/mime.types;
    # Simulated operator receiver, local to this runner. No real messages.
    server {
        listen 127.0.0.1:18443 ssl;
        ssl_certificate $tmp/fullchain.pem;
        ssl_certificate_key $tmp/privkey.pem;
        access_log off;
        location = /incident {
            if (\$request_method != POST) { return 405; }
            if (\$content_type != application/json) { return 415; }
            return 204;
        }
        location = /redirect { return 307 /incident; }
    }
EOF
sed -e "s|/opt/remotedesk/current|$tmp/current|g;s|/etc/remotedesk/tls|$tmp|g;s|/var/log/nginx|$tmp|g;s|listen 443|listen 127.0.0.1:443|" "$ops/nginx.conf" >> nginx.conf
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
# Use only a loopback TLS receiver. Refuse redirects even within that origin.
alert() {
    printf 'https://127.0.0.1:18443/%s\n' "$1" > app/webhook-url
    SSL_CERT_FILE="$tmp/fullchain.pem" python3 -I "$ops/alert.py" remotedesk-probe
}
alert incident
if alert redirect 2>/dev/null; then exit 1; fi
echo "ALERT_HTTPS_PASS delivered locally, rejected redirect"
rm -f app/webhook-url

# Small read-only workload through Nginx, the API pool and PostgreSQL.
status() {
    curl -q -sS --max-time 5 --noproxy '*' --resolve desk.example.org:443:127.0.0.1 \
        -o /dev/null -w "$1" "$REMOTEDESK_HTTPS_ORIGIN/api/v1/status"
}
export LC_ALL=C
sleep 1
for batch in {1..4}; do
    requests=()
    for worker in {1..8}; do
        status '%{http_code} %{time_total}\n' > "sample-$batch-$worker" &
        requests+=("$!")
    done
    for request in "${requests[@]}"; do wait "$request"; done
done
sort -nk2 sample-* | awk '
    $1 != 200 || NF != 2 {bad=1}
    NR == 31 {p95=$2}
    END {if (bad || NR != 32) exit 1; printf "HTTPS_STATUS_PASS requests=32 concurrency=8 p95_ms=%.1f\n", p95*1000}'
sleep 1
pg_ctl -D db -m fast -w stop
[[ $(status '%{http_code}') == 503 ]]
if ./server healthcheck; then exit 1; fi
start_db
./server healthcheck
bash "$ops/probe.sh" --loopback
echo "POSTGRES_RECOVERY_PASS"

stop_api
activate incomplete
if bash "$ops/probe.sh" --loopback; then exit 1; fi
stop_api
activate good
bash "$ops/probe.sh" --loopback
echo "RELEASE_ROLLBACK_PASS"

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
# Only after the backup/restore assertions, on the runner's original disposable DB.
PGDATABASE=remotedesk timeout 100 node "$GITHUB_WORKSPACE/tests/capacity.mjs"
