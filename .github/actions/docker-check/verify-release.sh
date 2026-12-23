#!/usr/bin/env bash
set -euo pipefail
image=$1
version=$2
revision=$3
if [[ "$version" =~ ^sha256:[a-f0-9]{64}$ ]]; then
  ref="$image@$version"
else
  ref="$image:$version"
fi
index=$(docker buildx imagetools inspect "$ref" --raw)
for arch in amd64 arm64; do
  child=$(jq -er --arg arch "$arch" '
    [.manifests[] | select(.platform.os == "linux" and .platform.architecture == $arch)] |
    if length == 1 then .[0].digest else error("expected exactly one Linux platform manifest") end
  ' <<< "$index")
  [[ "$child" =~ ^sha256:[a-f0-9]{64}$ ]]
  docker buildx imagetools inspect "$image@$child" --format '{{json .Image}}' |
    jq -e --arg arch "$arch" --arg revision "$revision" '
      .os == "linux" and .architecture == $arch and
      .config.Labels["org.opencontainers.image.revision"] == $revision
    ' >/dev/null
done
