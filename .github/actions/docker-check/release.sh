#!/usr/bin/env bash
# A main version bump creates a lightweight Git tag after the platform tests.
# GITHUB_TOKEN tag pushes do not trigger new workflow runs, so both registry
# jobs independently verify that tag before emitting a release image tag.
set -euo pipefail
version=${1:?expected version}
image=${2:?registry image}
tag="refs/tags/v$version"
echo 'publish=false' >> "$GITHUB_OUTPUT"
if [[ "$GITHUB_EVENT_NAME" != push ]]; then exit 0; fi

if [[ "$GITHUB_REF" == refs/heads/main ]]; then
  if [[ "$BEFORE" =~ ^0+$ ]]; then exit 0; fi
  git show "$BEFORE:Cargo.toml" | python3 -c '
import sys,tomllib
old=tomllib.load(sys.stdin.buffer)["package"]["version"]
new=sys.argv[1]
import re
old_stable = re.fullmatch(r"\d+\.\d+\.\d+", old)
base = old.split("-", 1)[0]
old_tuple = tuple(map(int, base.split(".")))
new_tuple = tuple(map(int, new.split(".")))
if (old_stable and old_tuple < new_tuple) or (not old_stable and old_tuple <= new_tuple):
    print("bump")
' "$version" > "$RUNNER_TEMP/lvyou-bump"
  if ! grep -qx bump "$RUNNER_TEMP/lvyou-bump"; then exit 0; fi
  # Neither writer can move a tag. The other registry may have just created it.
  if ! git push origin "$GITHUB_SHA:$tag"; then
    echo "Checking if the other publisher created $tag"
  fi
elif [[ "$GITHUB_REF" != "$tag" ]]; then
  exit 0
fi
git fetch --no-tags origin "$tag"
[[ "$(git rev-parse 'FETCH_HEAD^{commit}')" == "$GITHUB_SHA" ]] || {
  echo "::error::Release tag does not match the tested commit"
  exit 1
}

# Do not replace a released image on retries. Fail closed on registry errors.
if result=$(docker buildx imagetools inspect "$image:$version" 2>&1); then
  echo "Release $image:$version already exists. Preserving its digest." >> "$GITHUB_STEP_SUMMARY"
elif grep -Eiq 'not found|manifest unknown|manifest_unknown' <<< "$result"; then
  echo 'publish=true' >> "$GITHUB_OUTPUT"
else
  echo "$result" >&2
  exit 1
fi
