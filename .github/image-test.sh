#!/usr/bin/env bash
# Runs deploy/compose.yaml as an operator is told to, with a made-up certificate and secret, and asks
# the server for what an operator asks. Publishes nothing. Needs the image tagged `khairan-server`
# and sudo on Linux (the secret and the backup folder go to the image's user). On Linux, with TARGET set to
# what the program was built for, it also measures what that takes in memory: this needs cargo and web/dist.
set -euo pipefail

work=$(mktemp -d)
# Docker Desktop shows a mounted file as its user's own; Linux does not.
linux() { [ "$(uname)" = Linux ]; }
compose() { docker compose --project-directory "$work" --project-name khairan-image-test "$@"; }
cleanup() {
    status=$?
    [ "$status" = 0 ] || compose logs --no-color | tail -50
    compose down --volumes --timeout 15 >/dev/null 2>&1 || true
    if linux; then sudo rm -rf "$work"; else rm -rf "$work"; fi
}
trap cleanup EXIT

# The owner and mode of the two directories, as the image holds them: a volume takes them from there.
files=$(docker create khairan-server)
listing=$(docker export "$files" | tar -tv --numeric-owner -f -)
docker rm "$files" >/dev/null
grep -E ' (var/|var/lib/|var/lib/khairan-server/|backup/)$' <<<"$listing"
grep -qE '^drwx------.*65532.+65532.* var/lib/khairan-server/$' <<<"$listing"
grep -qE '^drwx------.*65532.+65532.* backup/$' <<<"$listing"
grep -qE '^drwxr-xr-x.* var/lib/$' <<<"$listing"

cp deploy/compose.yaml deploy/Caddyfile deploy/config.toml "$work"
# The one change to the example: a free port of this computer, since a runner may hold 443.
sed -i.bak 's/ports: \["443:443"\]/ports: ["127.0.0.1::443"]/' "$work/compose.yaml"
grep -q '127.0.0.1::443' "$work/compose.yaml"
mkdir "$work/tls"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 \
    -subj '/CN=meetings.orbis.example' -addext 'subjectAltName=DNS:meetings.orbis.example' \
    -keyout "$work/tls/key.pem" -out "$work/tls/certificate.pem" 2>/dev/null
printf 'made-up-secret\n' >"$work/client-secret"
chmod 644 "$work/config.toml"
# The server refuses a secret that another user can read.
chmod 400 "$work/client-secret"
mkdir -m 700 "$work/backup"
if linux; then sudo chown 65532:65532 "$work/client-secret" "$work/backup"; fi

# A folder that others can write to is refused (Q51), and accepted when its mount is read-only, as
# Kubernetes mounts a ConfigMap: the server asks the mount, not the mode alone.
mkdir "$work/open"
cp "$work/config.toml" "$work/open"
# Written again, not copied: on Linux the first one is the image's user's already.
printf 'made-up-secret\n' >"$work/open/client-secret"
chmod 400 "$work/open/client-secret"
if linux; then sudo chown 65532:65532 "$work/open/client-secret"; fi
chmod 777 "$work/open"
check_open() {
    docker run --rm --network none -v "$work/open:/etc/khairan-server:$1" khairan-server \
        check-config --config /etc/khairan-server/config.toml 2>&1
}
echo "check-config, under a folder of mode 0777:"
said=$(check_open rw) && { echo "accepted: $said"; exit 1; }
grep -q 'which others can write to: chmod o-w /etc/khairan-server$' <<<"$said"
check_open ro | grep -qx 'the configuration is valid'

compose up --detach
id=$(compose ps --quiet server)

for _ in $(seq 30); do
    health=$(docker inspect --format '{{.State.Health.Status}}' "$id")
    [ "$health" = healthy ] && break
    sleep 1
done
echo "health: $health"
[ "$health" = healthy ]

# Read only, no capability, not root: as the engine runs it, not as the file says.
docker inspect --format '{{.HostConfig.ReadonlyRootfs}} {{.HostConfig.CapDrop}} {{.Config.User}}' "$id" |
    tee /dev/stderr | grep -qx 'true \[ALL\] 65532:65532'

echo "GET /api/v1/server, through the proxy:"
port=$(compose port proxy 443)
curl --fail --silent --show-error --retry 5 --retry-all-errors --cacert "$work/tls/certificate.pem" \
    --connect-to "meetings.orbis.example:443:127.0.0.1:${port##*:}" https://meetings.orbis.example/api/v1/server |
    tee /dev/stderr | grep -q '"name":"Orbis meetings"'
echo

echo "GET /, the web application that the binary holds:"
curl --fail --silent --show-error --cacert "$work/tls/certificate.pem" \
    --connect-to "meetings.orbis.example:443:127.0.0.1:${port##*:}" https://meetings.orbis.example/ | grep -q '<div id="app">'

# Another container of the same network is not the proxy: the server closes its connection (Q50). The
# proxy's own image has the client, and is here already.
echo "GET /api/v1/server, from another address than the proxy's:"
if docker run --rm --network khairan-image-test_inside --entrypoint wget caddy:2.10-alpine \
    -q -T 5 -O - http://server:8080/api/v1/server; then
    echo "the server answered somebody who is not its proxy"
    exit 1
fi
docker logs "$id" 2>&1 | grep -q '"event":"connection_refused"'

exec_server() { docker exec "$id" /khairan-server "$@" --config /etc/khairan-server/config.toml; }
exec_server backup /backup/first
exec_server check /backup/first

compose stop --timeout 15 server
[ "$(docker inspect --format '{{.State.ExitCode}}' "$id")" = 0 ]
docker logs "$id" 2>&1 | tail -20

# The program as the image holds it, with the allocator it is linked to: no other tells what it takes. CI
# sets TARGET and has what this needs. The release's own job has neither, and runs on a commit CI passed.
if ! linux || [ -z "${TARGET:-}" ]; then
    echo "TARGET is not set, or this is not Linux: the memory of the program is not measured"
else
    files=$(docker create khairan-server)
    docker cp "$files:/khairan-server" "$work/khairan-server"
    docker rm "$files" >/dev/null
    KHAIRAN_SERVER="$work/khairan-server" cargo test --locked --release --target "$TARGET" \
        --package khairan-server --test upload_memory -- --ignored --nocapture
fi
