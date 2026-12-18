#!/usr/bin/env bash
set -euo pipefail
image=${1:?image}
digest=${2:?digest}
[[ "$digest" =~ ^sha256:[a-f0-9]{64}$ ]]
docker buildx imagetools inspect "$image@$digest" --raw |
  jq -e '[.manifests[].platform | select(.os == "linux") | .architecture] | contains(["amd64","arm64"])'
{
  echo "### Verified image for $GITHUB_SHA"
  echo
  echo "\`$image@$digest\`"
  echo
  echo 'Linux amd64 and arm64'
} >> "$GITHUB_STEP_SUMMARY"

# Move floating tags only after verifying the published manifest. A rerun of
# an older commit must not make it the default installation again.
if [[ "$GITHUB_REF" == refs/heads/main && "$GITHUB_EVENT_NAME" != schedule ]]; then
  head=$(git ls-remote --exit-code origin refs/heads/main | cut -f1)
  if [[ "$head" == "$GITHUB_SHA" ]]; then
    docker buildx imagetools create -t "$image:main" -t "$image:latest" "$image@$digest"
  else
    echo "Skipping floating tags because main has advanced." >> "$GITHUB_STEP_SUMMARY"
  fi
fi
