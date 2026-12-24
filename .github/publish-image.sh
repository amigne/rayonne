#!/usr/bin/env bash
# Tags images that were pushed without a tag, one for each architecture.
# Usage: .github/publish-image.sh IMAGE vVERSION FOLDER
# FOLDER holds one empty file for each image, named after its digest.
set -euo pipefail
image=$1 tag=$2
version=${tag#v}

mapfile -t digests < <(ls "$3")
if [ "${#digests[@]}" -ne 2 ]; then
  echo "2 images expected, ${#digests[@]} found"
  exit 1
fi

tags=(--tag "$image:$version")
# `latest` is the highest version, but never a preview such as v1.0.0-rc.1. A
# correction of an old version does not take its place.
highest=$(git ls-remote --tags --refs origin 'v*' | sed 's|.*/||; /-/d' | sort -V | tail -1)
if [ "$tag" = "$highest" ]; then tags+=(--tag "$image:latest"); fi

docker buildx imagetools create "${tags[@]}" "${digests[@]/#/$image@sha256:}"
found=$(docker buildx imagetools inspect "$image:$version")
echo "$found"
for platform in linux/amd64 linux/arm64; do
  grep -q "Platform: *$platform" <<<"$found"
done
