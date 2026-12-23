#!/usr/bin/env bash
set -euo pipefail
image=${1:?image}
digest=${2:?digest}
[[ "$digest" =~ ^sha256:[a-f0-9]{64}$ ]]
bash "$(dirname "$0")/verify-release.sh" "$image" "$digest" "$GITHUB_SHA"
{
  echo "### Verified image for $GITHUB_SHA"
  echo
  echo "\`$image@$digest\`"
  echo
  echo 'Linux amd64 and arm64'
} >> "$GITHUB_STEP_SUMMARY"

# Immutable digest verification is deliberately separate from floating-tag
# promotion. Only the registry-wide serialized promotion job may write them.
