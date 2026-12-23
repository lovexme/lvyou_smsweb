#!/usr/bin/env bash
set -euo pipefail
echo 'eligible=false' >> "$GITHUB_OUTPUT"
if [[ "$GITHUB_REF" != refs/heads/main || "$GITHUB_EVENT_NAME" == schedule || "$GITHUB_EVENT_NAME" == pull_request ]]; then
  exit 0
fi
# A stale build should not even enter the registry's concurrency queue. GitHub
# can replace pending members of the same group, so an older completed build
# must not displace a pending new-main promotion. The locked promotion repeats
# this check to cover main advancing while this job transitions to the queue.
head=$(git ls-remote --exit-code origin refs/heads/main | cut -f1)
if [[ "$head" == "$GITHUB_SHA" ]]; then
  echo 'eligible=true' >> "$GITHUB_OUTPUT"
else
  echo 'Skipping floating tags because main has advanced.' >> "$GITHUB_STEP_SUMMARY"
fi
