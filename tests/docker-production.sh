#!/usr/bin/env bash
# Dedicated disposable runner. All public listeners are replaced by loopback in this fixture.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted && ${RUNNER_OS:-} == Linux ]]
umask 077
tmp=$(mktemp -d "$RUNNER_TEMP/rd-compose.XXXXXXXX")
archive=(target/packages/RemoteDesk-linux-amd64-"$GITHUB_SHA"-*.tar.gz)
[[ ${#archive[@]} == 1 && -s ${archive[0]} ]]
tar --same-permissions -xzf "${archive[0]}" -C "$tmp"
cd "$tmp"
lineage=/etc/letsencrypt/live/remotedesk
cfg=/etc/remotedesk-docker
sudo mkdir -p "$lineage"
sudo openssl req -nodes -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -x509 -days 1 \
    -subj /CN=desk.example.org -addext subjectAltName=DNS:desk.example.org,DNS:turn.example.org \
    -keyout "$lineage/privkey.pem" -out "$lineage/fullchain.pem"

# Exercise public address validation without assigning a public route to the runner.
sudo unshare --net bash -ec '
    ip link set lo up
    ip address add 1.1.1.1/32 dev lo
    bash ops/docker.sh init desk.example.org turn.example.org 1.1.1.1 1000
'
sudo sed -i -e 's/^listening-ip=.*/listening-ip=127.0.0.1/' -e 's/^relay-ip=.*/relay-ip=127.0.0.1/' \
    -e 's|^log-file=.*|log-file=stdout|' "$cfg/turn/turnserver.conf"
rd() { sudo env RD_TURN_NETWORK=service:api CURL_CA_BUNDLE="$lineage/fullchain.pem" bash ops/docker.sh "$@"; }
dc() {
    sudo env RD_TURN_NETWORK=service:api RD_RELEASE="$GITHUB_SHA" docker compose -p remotedesk-production \
        --env-file "$cfg/compose.env" -f ops/compose.yaml "$@"
}
cleanup() {
    result=$?
    if (( result )); then
        sudo docker inspect --format '{{.State.Status}} exit={{.State.ExitCode}} restarts={{.RestartCount}} {{range .State.Health.Log}}{{.Output}}{{end}}' "$(dc ps -aq turn)" || true
        dc logs --no-log-prefix --tail 120 turn 2>&1 |
            grep -Eiv 'secret|password|credential|private key|token|session|[0-9a-f]{32}' |
            sed -E 's/^.*(ERROR|WARNING|FATAL)/\1/' | sort -u | head -60 || true
    fi
    if [[ -f nginx.pid ]]; then sudo nginx -p "$tmp" -c "$tmp/nginx.conf" -s quit; fi
    dc down --timeout 15
}
trap cleanup EXIT
dc --profile tools config --format json | jq -e '
    .networks.private.internal and .volumes.pgdata.external and
    .services.turn.network_mode=="service:api" and .services.turn.cap_drop==["ALL"] and
    all(.services[]; (.ports // []) == [] and .network_mode!="host")'
rd up
dc ps -q | xargs sudo docker inspect | jq -e '
    length==4 and all(.[]; .State.Running and (.State.Restarting|not) and ((.HostConfig.PortBindings // {}) == {}))'
pid=$(sudo docker inspect --format '{{.State.Pid}}' "$(dc ps -q turn)")
(( pid > 0 ))
sudo grep -Eq '^CapEff:[[:space:]]+0+$' "/proc/$pid/status"
sudo nsenter -t "$pid" -n timeout 10 openssl s_client -connect 127.0.0.1:5349 \
    -servername turn.example.org -verify_hostname turn.example.org -verify_return_error \
    -CAfile "$lineage/fullchain.pem" -brief </dev/null
{
    echo "user www-data; pid $tmp/nginx.pid; events {} http {"
    rd nginx | sed 's/listen 443 ssl/listen 127.0.0.1:443 ssl/'
    echo '}'
} > nginx.conf
sudo nginx -t -p "$tmp" -c "$tmp/nginx.conf"
sudo nginx -p "$tmp" -c "$tmp/nginx.conf"
rd check
printf '{"email":"fixture@example.test","password":"%s"}' "$(openssl rand -hex 24)" > login
dc run --rm --no-deps -T admin create-account < login
age-keygen -o identity 2>/dev/null
age-keygen -y identity | sudo tee "$cfg/backup/recipients" >/dev/null
rd backup
sudo bash -c 'cat /var/lib/remotedesk-docker-backup/*.dump.age' | age -d -i identity |
    dc exec -T -u postgres db pg_restore --list > list
grep -q 'TABLE DATA public accounts' list
rd up
rd check
sudo curl -qfsS --max-time 6 --noproxy '*' --cacert "$lineage/fullchain.pem" \
    --resolve desk.example.org:443:127.0.0.1 -H 'Origin: https://desk.example.org' \
    -H 'Content-Type: application/json' -H 'X-RemoteDesk-Request: 1' \
    --data-binary @login https://desk.example.org/api/v1/auth/login -o /dev/null
rd metrics > metrics
grep -q '^remotedesk_relay_link_percent ' metrics
echo 'Docker production gateway, TURN TLS, login, backup and repeated startup passed'
