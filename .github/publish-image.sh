#!/usr/bin/env bash
# Publishes the images of a version, one for each architecture, under the same tags.
# Usage: .github/publish-image.sh IMAGE vVERSION FOLDER
# FOLDER holds one OCI archive for each image, as `docker buildx build` exports them.
# Skopeo sends them: the machines of GitHub have it.
set -euo pipefail
image=$1 tag=$2
version=${tag#v}

archives=("$3"/*.tar)
if [ "${#archives[@]}" -ne 2 ]; then
  echo "2 images expected, ${#archives[@]} found"
  exit 1
fi
# Without a tag of their own: one is made below for both.
digests=()
for archive in "${archives[@]}"; do
  digest=$(tar -xOf "$archive" index.json | jq -er '.manifests[0].digest')
  skopeo copy --all --preserve-digests ${REGISTRY_OPTIONS:+"$REGISTRY_OPTIONS"} \
    "oci-archive:$archive" "docker://$image@$digest"
  digests+=("$digest")
done

tags=(--tag "$image:$version")
# `latest` is the highest version, but never a preview such as v1.0.0-rc.1. A
# correction of an old version does not take its place.
highest=$(git ls-remote --tags --refs origin 'v*' | sed 's|.*/||; /-/d' | sort -V | tail -1)
if [ "$tag" = "$highest" ]; then tags+=(--tag "$image:latest"); fi

docker buildx imagetools create "${tags[@]}" "${digests[@]/#/$image@}"
found=$(docker buildx imagetools inspect "$image:$version")
echo "$found"
for platform in linux/amd64 linux/arm64; do
  grep -q "Platform: *$platform" <<<"$found"
done
