#!/usr/bin/env bash
# No registry, network, or actual Docker daemon. GitHub job concurrency is
# represented by a common lock; also assert the real workflow declarations.
set -euo pipefail
root=$(cd "$(dirname "$0")/../../.." && pwd)
check="$root/.github/actions/docker-check"
for workflow in docker-push manual-push; do
  grep -Fq 'group: docker-promote-hub-main' "$root/.github/workflows/$workflow.yml"
  grep -Fq 'cancel-in-progress: false' "$root/.github/workflows/$workflow.yml"
  grep -Fq 'docker-check/promote.sh' "$root/.github/workflows/$workflow.yml"
  grep -Fq 'docker-check/promotion-eligible.sh' "$root/.github/workflows/$workflow.yml"
  grep -Fq "outputs.promote == 'true'" "$root/.github/workflows/$workflow.yml"
done
grep -Fq 'group: docker-promote-ghcr-main' "$root/.github/workflows/docker-publish.yml"
grep -Fq 'cancel-in-progress: false' "$root/.github/workflows/docker-publish.yml"
grep -Fq 'docker-check/promote.sh' "$root/.github/workflows/docker-publish.yml"
grep -Fq 'docker-check/promotion-eligible.sh' "$root/.github/workflows/docker-publish.yml"
grep -Fq "outputs.promote == 'true'" "$root/.github/workflows/docker-publish.yml"
if grep -Fq 'imagetools create' "$check/record.sh"; then
  echo 'Non-serialized verification must not write aliases' >&2
  exit 1
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export MOCK="$tmp"
export OLD=$(printf '1%.0s' {1..40}) NEW=$(printf '2%.0s' {1..40})
export OLD_DIGEST="sha256:$(printf 'a%.0s' {1..64})"
export NEW_DIGEST="sha256:$(printf 'b%.0s' {1..64})"
export GITHUB_REF=refs/heads/main GITHUB_EVENT_NAME=push
export GITHUB_STEP_SUMMARY="$tmp/summary"
export GITHUB_OUTPUT="$tmp/output"
printf '%s\n' "$OLD" > "$tmp/head"
mkdir "$tmp/bin"
cat > "$tmp/bin/git" <<'MOCK_GIT'
#!/usr/bin/env bash
set -euo pipefail
[[ "$*" == 'ls-remote --exit-code origin refs/heads/main' ]]
printf '%s\trefs/heads/main\n' "$(cat "$MOCK/head")"
MOCK_GIT
cat > "$tmp/bin/docker" <<'MOCK_DOCKER'
#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
p = Path(os.environ["MOCK"])
old, new = os.environ["OLD_DIGEST"], os.environ["NEW_DIGEST"]
revs = {old: os.environ["OLD"], new: os.environ["NEW"]}
children = {
    old: ["sha256:" + "c"*64, "sha256:" + "d"*64],
    new: ["sha256:" + "e"*64, "sha256:" + "f"*64],
}
args = sys.argv[1:]
assert args[:2] == ["buildx", "imagetools"], args
if args[2] == "create":
    assert args[3:7] == ["-t", "fixture/image:main", "-t", "fixture/image:latest"], args
    digest = args[7].split("@")[1]
    if os.environ.get("PAUSE_OLD") == "1":
        (p/"old-ready").touch()
        until = time.monotonic() + 10
        while not (p/"release-old").exists():
            if time.monotonic() >= until:
                raise RuntimeError("test did not release old promotion")
            time.sleep(0.02)
    for tag in ["main", "latest"]:
        (p/tag).write_text(digest)
    sys.exit(0)
assert args[2] == "inspect", args
ref = args[3]
if "@" in ref:
    value = ref.rsplit("@", 1)[1]
else:
    value = (p/ref.rsplit(":",1)[1]).read_text()
if args[4] == "--raw":
    print(json.dumps({"manifests":[
        {"digest": child, "platform":{"os":"linux","architecture":arch}}
        for child,arch in zip(children[value],["amd64","arm64"])
    ]}))
else:
    assert args[4:] == ["--format", "{{json .Image}}"]
    digest = next(d for d, cs in children.items() if value in cs)
    i = children[digest].index(value)
    print(json.dumps({"os":"linux","architecture":["amd64","arm64"][i],
        "config":{"Labels":{"org.opencontainers.image.revision":revs[digest]}}}))
MOCK_DOCKER
chmod +x "$tmp/bin/git" "$tmp/bin/docker"
export PATH="$tmp/bin:$PATH"
image=fixture/image

# Distinct commit build/verification cannot mutate any floating tag.
GITHUB_SHA="$OLD" bash "$check/record.sh" "$image" "$OLD_DIGEST"
[[ ! -e "$tmp/main" && ! -e "$tmp/latest" ]]
GITHUB_SHA="$OLD" bash "$check/promotion-eligible.sh"
[[ "$(tail -1 "$GITHUB_OUTPUT")" == eligible=true ]]
if GITHUB_SHA="$OLD" bash "$check/promote.sh" "$image" "$NEW_DIGEST"; then
  echo 'Wrong revision unexpectedly passed promotion' >&2
  exit 1
fi
[[ ! -e "$tmp/main" && ! -e "$tmp/latest" ]]

# Model the former TOCTOU: old publisher passes its branch-head check and
# pauses just before writes, then main advances and the new publisher starts.
# Both promotion jobs use the SAME concurrency key in the real workflows.
(
  flock -x 9
  PAUSE_OLD=1 GITHUB_SHA="$OLD" bash "$check/promote.sh" "$image" "$OLD_DIGEST"
) 9>"$tmp/registry-lock" &
old_pid=$!
for ((i=0; i<200; i++)); do
  [[ -e "$tmp/old-ready" ]] && break
  sleep .05
done
[[ -e "$tmp/old-ready" ]]
printf '%s\n' "$NEW" > "$tmp/head"
GITHUB_SHA="$OLD" bash "$check/promotion-eligible.sh"
[[ "$(tail -1 "$GITHUB_OUTPUT")" == eligible=false ]]
GITHUB_SHA="$NEW" bash "$check/promotion-eligible.sh"
[[ "$(tail -1 "$GITHUB_OUTPUT")" == eligible=true ]]
(
  flock -x 9
  GITHUB_EVENT_NAME=workflow_dispatch GITHUB_SHA="$NEW" bash "$check/promote.sh" "$image" "$NEW_DIGEST"
) 9>"$tmp/registry-lock" &
new_pid=$!
touch "$tmp/release-old"
wait "$old_pid"
wait "$new_pid"
[[ "$(cat "$tmp/main")" == "$NEW_DIGEST" && "$(cat "$tmp/latest")" == "$NEW_DIGEST" ]]
# An older rerun after new publication is skipped even with a valid image.
GITHUB_SHA="$OLD" bash "$check/promote.sh" "$image" "$OLD_DIGEST"
[[ "$(cat "$tmp/main")" == "$NEW_DIGEST" && "$(cat "$tmp/latest")" == "$NEW_DIGEST" ]]
# There are no stable-version alias writes anywhere in this promotion path.
[[ ! -e "$tmp/5.8.0" && ! -e "$tmp/5.9.0" ]]
echo 'Serialized floating-tag promotion smoke passed'
