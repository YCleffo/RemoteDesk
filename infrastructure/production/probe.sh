#!/usr/bin/env bash
set -euo pipefail
umask 077
# Manual checks fail on the first error. Confirm a scheduled failure before
# systemd triggers OnFailure. Each invocation can make eight 6s requests.
if [[ $# == 1 && $1 == --scheduled ]]; then
    if bash "$0"; then exit 0; fi
    sleep 5
    exec bash "$0"
fi
origin=${REMOTEDESK_HTTPS_ORIGIN:?}
[[ $origin =~ ^https://[a-z0-9.-]+$ ]]
routing=()
if [[ $* == --loopback ]]; then
    routing=(--resolve "${origin#https://}:443:127.0.0.1")
elif (( $# )); then
    exit 2
fi
dir=$(mktemp -d)
trap 'rm -f -- "$dir/headers" "$dir/body"; rmdir "$dir"' EXIT
get() {
    curl -q -sS "${routing[@]}" --noproxy '*' --connect-timeout 3 --max-time 6 --max-filesize 16384 \
        --proto '=https' -D "$dir/headers" -o "$dir/body" -w '%{http_code}' "$origin$1"
}
[[ $(get /) == 200 ]]
grep -qi '^strict-transport-security: max-age=31536000' "$dir/headers"
grep -qi '^content-security-policy: ' "$dir/headers"
grep -q 'id="app"' "$dir/body"
[[ $(get /api/v1/status) == 200 ]]
grep -Eqi '^x-remotedesk-registration: disabled[[:space:]]*$' "$dir/headers"
jq -e '.service=="remotedesk" and .status=="ok" and .stage=="desktop" and .remoteAccess==true' "$dir/body" >/dev/null
for path in auth/me devices grants agent/me; do
    [[ $(get "/api/v1/$path") == 401 ]]
done
[[ $(get /readyz) == 404 ]]
[[ $(get /metrics) == 404 ]]
echo "RemoteDesk HTTPS, registration policy and anonymous checks passed"
