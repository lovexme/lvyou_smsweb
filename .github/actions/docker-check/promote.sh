#!/usr/bin/env bash
set -euo pipefail
image=${1:?image}
digest=${2:?digest}
[[ "$digest" =~ ^sha256:[a-f0-9]{64}$ ]]
[[ "$GITHUB_SHA" =~ ^[a-f0-9]{40}$ ]]
# Called only within a promotion job whose concurrency key is per registry,
# shared between all automatic and manual main publishers. The check and both
# alias writes must stay inside that job; serializing only by SHA is insufficient.
if [[ "$GITHUB_REF" != refs/heads/main || "$GITHUB_EVENT_NAME" == schedule || "$GITHUB_EVENT_NAME" == pull_request ]]; then
  echo "Skipping floating tags outside a main publish." >> "$GITHUB_STEP_SUMMARY"
  exit 0
fi
bash "$(dirname "$0")/verify-release.sh" "$image" "$digest" "$GITHUB_SHA"
head=$(git ls-remote --exit-code origin refs/heads/main | cut -f1)
if [[ "$head" != "$GITHUB_SHA" ]]; then
  echo "Skipping floating tags because main has advanced." >> "$GITHUB_STEP_SUMMARY"
  exit 0
fi
docker buildx imagetools create -t "$image:main" -t "$image:latest" "$image@$digest"
# Confirm both floating aliases expose the tested manifest, not just a valid
# architecture list. Include attestations in the comparison as well.
expected=$(docker buildx imagetools inspect "$image@$digest" --raw | jq -cS .)
for tag in main latest; do
  actual=$(docker buildx imagetools inspect "$image:$tag" --raw | jq -cS .)
  [[ "$actual" == "$expected" ]]
done
echo "Promoted main and latest to $image@$digest for $GITHUB_SHA" >> "$GITHUB_STEP_SUMMARY"
