#!/usr/bin/env bash
# Run the real panel template on a Linux runner, including a NAS-style bind mount.
set -euo pipefail
arch=${1:?architecture}
image=${2:?local image}
version=${3:?expected version}
project="lvyou-panel-$arch-$$"
workdir=$(mktemp -d)
export SERVER_PORT=18080 BMUIUSER=panel-test LVYOU_IMAGE="$image"
export BMHEARTBEATWINDOWSECS=1800 BMPROBEINTERVALSECS=0
# Test the Compose default rather than an inherited operator override.
unset BMSETUPMODE
export BMSCANCIDR=192.168.31.0/24 BMREQUIREDB=0
export LVYOU_DATA_VOLUME="$project-data" DOCKER_DEFAULT_PLATFORM="linux/$arch"
BMUIPASS=$(openssl rand -hex 24)
export BMUIPASS
compose=(docker compose -p "$project" -f deploy/compose.panel.yml -f "$workdir/panel.yml")
cleanup() {
  "${compose[@]}" down --timeout 3 --volumes || true
  sudo rm -rf -- "$workdir"
}
trap cleanup EXIT

# Avoid collisions with any existing service. Replace only the container name
# and specify the tested platform explicitly even under QEMU.
cat > "$workdir/panel.yml" <<YAML
services:
  lvyou-smsweb:
    container_name: $project
    platform: linux/$arch
YAML
verify_panel() {
  "${compose[@]}" up --detach --no-build --pull never
  [[ $(docker inspect -f '{{.HostConfig.NetworkMode}}' "$project") == "${2:-host}" ]]
  # Ensure explicit operator values survive Compose interpolation; zero disables probing.
  [[ $(docker exec "$project" printenv BMHEARTBEATWINDOWSECS) == "$BMHEARTBEATWINDOWSECS" ]]
  [[ $(docker exec "$project" printenv BMPROBEINTERVALSECS) == "$BMPROBEINTERVALSECS" ]]
  [[ $(docker exec "$project" printenv BMSCANCIDR) == "$BMSCANCIDR" ]]
  [[ $(docker exec "$project" printenv BMREQUIREDB) == "$BMREQUIREDB" ]]
  [[ $(docker inspect -f '{{.HostConfig.RestartPolicy.Name}}:{{.HostConfig.RestartPolicy.MaximumRetryCount}}' "$project") == on-failure:3 ]]
  [[ $(docker inspect -f '{{range .Mounts}}{{if eq .Destination "/var/lib/lvyou-smsweb"}}{{.Type}}{{end}}{{end}}' "$project") == "$1" ]]
  for _ in {1..90}; do
    if [[ $(docker inspect -f '{{.State.Health.Status}}' "$project") == healthy ]]; then
      curl --noproxy '*' -fsS --max-time 10 "http://127.0.0.1:$SERVER_PORT/api/health" |
        jq -e --arg expected "$version" '.status == "ok" and .db == "ok" and .version == $expected'
      [[ $(docker inspect -f '{{.RestartCount}}' "$project") == 0 ]]
      docker exec "$project" test -s /var/lib/lvyou-smsweb/data.db
      return
    fi
    sleep 1
  done
  docker logs --tail 30 "$project"
  return 1
}

# Fresh bind mounts exercise web setup. Keep credentials off stdout and out of argv.
verify_login() {
  jq -Rnc '{password:input}' < "$workdir/password" |
    curl --noproxy '*' -fsS --max-time 60 -c "$workdir/cookies" -H 'Content-Type: application/json' --data-binary @- "http://127.0.0.1:$SERVER_PORT/api/login" |
    jq -e --arg user "$BMUIUSER" '.ok and .username == $user'
  curl --noproxy '*' -fsS --max-time 10 -b "$workdir/cookies" "http://127.0.0.1:$SERVER_PORT/api/me" |
    jq -e --arg user "$BMUIUSER" '.username == $user'
}

verify_setup() {
  local origin="http://127.0.0.1:$SERVER_PORT" replay denied
  local code_file=/var/lib/lvyou-smsweb/data.db.setup-code
  local -a http=(curl --noproxy '*' -fsS --max-time 60)
  local -a setup_json=(-H "Origin: $origin" -H 'Content-Type: application/json')
  "${http[@]}" "$origin/api/setup/status" |
    jq -e '.ok and .required == true and .code_required == false'
  docker exec "$project" test ! -e "$code_file"
  # A browser on a domain/HTTPS reverse proxy can use the same first-run wizard.
  # Exercise forwarded public authority and a rewritten upstream Host; use
  # reserved fixture names only, with no public endpoint contacted.
  "${http[@]}" -H 'Host: nas.example.test' -H 'Origin: https://nas.example.test' \
    -H 'X-Forwarded-Proto: https' -H 'Content-Type: application/json' --data-binary '{}' "$origin/api/setup/inspect" | jq -e '.ok'
  "${http[@]}" -H 'Host: backend:8000' \
    -H 'Sec-Fetch-Site: same-origin' -H 'Content-Type: application/json' --data-binary '{}' "$origin/api/setup/inspect" | jq -e '.ok'
  denied=$(curl --noproxy '*' -sS --max-time 30 -o /dev/null -w '%{http_code}' -H 'Origin: http://localhost' -H 'Content-Type: application/json' --data-binary '{}' "$origin/api/setup/inspect")
  [[ "$denied" == 403 ]]
  "${http[@]}" "${setup_json[@]}" --data-binary '{}' "$origin/api/setup/inspect" |
    jq -e --arg user "$BMUIUSER" '.ok and .username == $user and .deployment.checks.dbWritable == true'
  openssl rand -hex 24 > "$workdir/password"
  jq -Rc '{password: .}' < "$workdir/password" |
    "${http[@]}" "${setup_json[@]}" --data-binary @- "$origin/api/setup/complete" |
    jq -e --arg user "$BMUIUSER" '.ok and .username == $user'
  "${http[@]}" "$origin/api/setup/status" | jq -e '.ok and .required == false'
  docker exec "$project" test ! -e "$code_file"
  replay=$(jq -Rc '{password: .}' < "$workdir/password" |
    curl --noproxy '*' -sS --max-time 30 -o /dev/null -w '%{http_code}' \
      "${setup_json[@]}" --data-binary @- "$origin/api/setup/complete")
  [[ "$replay" == 409 ]]
  verify_login
  "${compose[@]}" stop
  "${compose[@]}" rm --force
  BMREQUIREDB=1 verify_panel "$@"
  docker exec "$project" test ! -e "$code_file"
  verify_login
}

# Fresh preseeded password: no wizard or setup code; test the password-only
# login, then recreate with a different environment password and same volume.
printf '%s\n' "$BMUIPASS" > "$workdir/password"
verify_panel volume
curl --noproxy '*' -fsS --max-time 10 "http://127.0.0.1:$SERVER_PORT/api/setup/status" |
  jq -e '.ok and .required == false and .code_required == false'
docker exec "$project" test ! -e /var/lib/lvyou-smsweb/data.db.setup-code
verify_login
"${compose[@]}" stop
"${compose[@]}" rm --force
BMUIPASS=$(openssl rand -hex 24)
BMREQUIREDB=1 verify_panel volume
curl --noproxy '*' -fsS --max-time 10 "http://127.0.0.1:$SERVER_PORT/api/setup/status" |
  jq -e '.ok and .required == false'
verify_login
# The replacement env value must not replace the already-set UI password.
denied=$(printf '%s\n' "$BMUIPASS" | jq -Rnc '{password:input}' |
  curl --noproxy '*' -sS --max-time 60 -o /dev/null -w '%{http_code}' \
    -H 'Content-Type: application/json' --data-binary @- "http://127.0.0.1:$SERVER_PORT/api/login")
[[ "$denied" == 401 ]]
"${compose[@]}" down --timeout 3 --volumes
sudo install -d -m 0700 -o 1000 -g 1000 "$workdir/data"
cat >> "$workdir/panel.yml" <<YAML
    volumes:
      - "$workdir/data:/var/lib/lvyou-smsweb"
YAML
BMUIPASS=
verify_panel bind
verify_setup bind
sudo test -s "$workdir/data/data.db"

# Stock Bridge template, custom published port and passwordless first run.
"${compose[@]}" down --timeout 3 --volumes
export LVYOU_HOST_IP=127.0.0.1 LVYOU_HOST_PORT=18081
SERVER_PORT=$LVYOU_HOST_PORT
cat > "$workdir/bridge.yml" <<YAML
services:
  lvyou-smsweb:
    container_name: $project
    platform: linux/$arch
YAML
compose=(docker compose -p "$project" -f deploy/compose.bridge.yml -f "$workdir/bridge.yml")
verify_panel volume "${project}_default"
verify_setup volume "${project}_default"
