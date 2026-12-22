#!/usr/bin/env bash
# Container-level migration from the 5.5.10 release commit (not the candidate reused).
set -euo pipefail
candidate=$1
version=$2
baseline=lovexme/lvyou-smsweb:sha-c85975c5123f8a5860e12f92e8646e735feb255b
name="lvyou-upgrade-$$"
work=$(mktemp -d)
cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  sudo rm -rf "$work"
}
trap cleanup EXIT
sudo install -d -m 0700 -o 1000 -g 1000 "$work/data" "$work/wrong"
export BMUIUSER=upgrade-test
BMUIPASS=$(openssl rand -hex 24)
printf '%s\n' "$BMUIPASS" > "$work/password"
args=(--platform linux/amd64 --name "$name" --read-only --tmpfs /tmp
      --cap-drop ALL --security-opt no-new-privileges:true
      -e BMUIUSER -e BMPROBEINTERVALSECS=0 -p 127.0.0.1::8000)
verify_health() {
  for _ in {1..60}; do
    url="http://$(docker port "$name" 8000/tcp)"
    if curl -fs --max-time 3 "$url/api/health" | jq -e --arg version "$1" '.status == "ok" and .db == "ok" and .version == $version'; then
      return 0
    fi
    sleep 1
  done
  docker logs --tail 25 "$name"
  return 1
}
login_legacy() {
  jq -Rnc --arg username "$BMUIUSER" '{username:$username,password:input}' < "$work/password" |
    curl -fsS --max-time 60 -c "$work/cookies" -H 'Content-Type: application/json' --data-binary @- "$url/api/login" |
    jq -e --arg username "$BMUIUSER" '.ok and .username == $username'
}
docker pull --platform linux/amd64 "$baseline"
BMUIPASS=$BMUIPASS docker run -d "${args[@]}" -v "$work/data:/var/lib/lvyou-smsweb" -e BMUIPASS "$baseline"
verify_health 5.5.10
login_legacy
docker stop -t 5 "$name"
docker rm "$name"
# Insert one local fixture after old-version initialization; no device is reachable or contacted.
sudo python3 - "$work/data/data.db" <<'PY'
from contextlib import closing
import sqlite3
import sys
with closing(sqlite3.connect(sys.argv[1])) as db:
    db.execute("INSERT INTO devices (devId, ip) VALUES (?, ?)", ("ci-upgrade-sentinel", "192.0.2.1"))
    db.commit()
PY
docker run -d "${args[@]}" -v "$work/data:/var/lib/lvyou-smsweb" -e BMREQUIREDB=1 "$candidate"
verify_health "$version"
rm -f "$work/cookies"
jq -Rnc '{password:input}' < "$work/password" |
  curl -fsS --max-time 60 -c "$work/cookies" -H 'Content-Type: application/json' --data-binary @- "$url/api/login" |
  jq -e --arg username "$BMUIUSER" '.ok and .username == $username'
login_legacy
curl -fsS --max-time 10 -b "$work/cookies" "$url/api/devices" |
  jq -e '.items | any(.devId == "ci-upgrade-sentinel" and .ip == "192.0.2.1")'
sudo find "$work/data/data.db.backups" -name "upgrade-$version-*.sqlite" -size +0c -print -quit | grep -q .
docker rm -f "$name"

if timeout 45 docker run "${args[@]}" -v "$work/wrong:/var/lib/lvyou-smsweb" -e BMREQUIREDB=1 "$candidate"; then
  echo 'Wrong volume unexpectedly accepted' >&2
  exit 1
fi
[[ $(docker inspect -f '{{.State.ExitCode}}' "$name") == 1 ]]
docker logs "$name" 2>&1 | grep -F BMREQUIREDB
sudo test ! -e "$work/wrong/data.db"
