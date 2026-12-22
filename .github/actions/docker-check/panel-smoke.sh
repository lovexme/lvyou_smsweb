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
  [[ $(docker inspect -f '{{.HostConfig.NetworkMode}}' "$project") == host ]]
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
verify_setup() {
  local url="http://127.0.0.1:$SERVER_PORT/api/setup"
  local code_file=/var/lib/lvyou-smsweb/data.db.setup-code
  local -a http=(curl --noproxy '*' -fsS --max-time 60)
  "${http[@]}" "$url/status" | jq -e '.ok and .required == true'
  docker exec "$project" test -s "$code_file"
  docker exec "$project" cat "$code_file" |
    jq -Rc '{code: .}' |
    "${http[@]}" -H 'Content-Type: application/json' --data-binary @- "$url/inspect" |
    jq -e --arg user "$BMUIUSER" '.ok and .username == $user and .deployment.checks.dbWritable == true'
  { docker exec "$project" cat "$code_file"; openssl rand -hex 24; } |
    jq -Rnc '{code: input, password: input}' |
    "${http[@]}" -H 'Content-Type: application/json' --data-binary @- "$url/complete" |
    jq -e --arg user "$BMUIUSER" '.ok and .username == $user'
  "${http[@]}" "$url/status" | jq -e '.ok and .required == false'
  docker exec "$project" test ! -e "$code_file"
}

verify_panel volume
curl --noproxy '*' -fsS --max-time 10 "http://127.0.0.1:$SERVER_PORT/api/setup/status" |
  jq -e '.ok and .required == false'
"${compose[@]}" down --timeout 3 --volumes
sudo install -d -m 0700 -o 1000 -g 1000 "$workdir/data"
cat >> "$workdir/panel.yml" <<YAML
    volumes:
      - "$workdir/data:/var/lib/lvyou-smsweb"
YAML
BMUIPASS=
verify_panel bind
verify_setup
sudo test -s "$workdir/data/data.db"
