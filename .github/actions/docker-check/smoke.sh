#!/usr/bin/env bash
set -euo pipefail
version=${1:?expected package version}
port=18080

check_app() {
  local url health html asset
  url="http://$(docker port "$name" "$port/tcp")"
  for _ in {1..90}; do
    [[ $(docker inspect -f '{{.State.Running}}' "$name") == true ]] || break
    if health=$(curl -fs --max-time 3 "$url/api/health"); then
      jq -e --arg expected "$version" \
        '.db == "ok" and .status == "ok" and .version == $expected' <<< "$health"
      html=$(curl -fsS --max-time 10 "$url/")
      grep -F 'id="app"' <<< "$html"
      asset=$(grep -oE '/static/assets/[A-Za-z0-9_.-]+[.]js' <<< "$html" | head -n 1)
      curl -fsS --max-time 15 -o /dev/null "$url$asset"
      docker exec "$name" test -s /var/lib/lvyou-smsweb/data.db
      return 0
    fi
    sleep 1
  done
  docker logs --tail 30 "$name"
  return 1
}

check_native_installer() (
  set -euo pipefail
  local root
  [[ $(id -u) != 0 ]] || {
    echo 'Native installer smoke must run as an unprivileged runner user' >&2
    return 1
  }
  root=$(mktemp -d)
  trap 'rm -rf -- "$root"' EXIT
  docker cp "$name:/usr/local/bin/lvyou-smsweb-rust" "$root/lvyou-smsweb-rust"
  chmod 0755 "$root/lvyou-smsweb-rust"
  timeout 180 bash tests/native-install-smoke.sh "$root/lvyou-smsweb-rust" "$version"
)

for arch in amd64 arm64; do
  echo "Testing linux/$arch"
  name="lvyou-test-$arch-$$"
  image="lvyou-smoke:$arch"
  docker buildx build --platform "linux/$arch" --load -t "$image" -f deploy/Dockerfile .
  [[ $(docker image inspect -f '{{.Architecture}}' "$image") == "$arch" ]]
  volume=$(docker volume create)
  trap 'docker rm -f "$name" >/dev/null 2>&1 || true; docker volume rm "$volume" >/dev/null' EXIT
  args=(--platform "linux/$arch" --name "$name" --read-only --tmpfs /tmp
        --cap-drop ALL --security-opt no-new-privileges:true
        -v "$volume:/var/lib/lvyou-smsweb" -e "SERVER_PORT=$port" -p "127.0.0.1::$port")
  BMUIPASS=$(openssl rand -hex 24) docker run -d "${args[@]}" -e BMUIPASS "$image"
  check_app
  docker restart -t 3 "$name"
  check_app
  # Upgrade-only mode must reuse the initialized database without an env password.
  docker rm -f "$name"
  docker run -d "${args[@]}" -e BMREQUIREDB=1 "$image"
  check_app
  [[ $(docker inspect -f '{{.RestartCount}}' "$name") == 0 ]]
  if [[ "$arch" == amd64 ]]; then
    echo 'Checking native installer with the release image binary'
    check_native_installer
  fi
  # A new, empty volume must never be initialized in upgrade-only mode.
  docker rm -f "$name"
  if timeout 90 docker run "${args[@]}" -e BMREQUIREDB=1 \
      -e BMDB=/var/lib/lvyou-smsweb/missing.db "$image"; then
    echo 'Missing DB unexpectedly accepted' >&2
    exit 1
  fi
  [[ $(docker inspect -f '{{.State.ExitCode}}' "$name") == 1 ]]
  docker logs "$name" 2>&1 | grep -F 'BMREQUIREDB'
  docker rm -f "$name"
  docker volume rm "$volume"
  trap - EXIT
  bash "$(dirname "$0")/panel-smoke.sh" "$arch" "$image" "$version"
  if [[ "$arch" == amd64 ]]; then
    bash "$(dirname "$0")/upgrade-smoke.sh" "$image" "$version"
  fi
done
