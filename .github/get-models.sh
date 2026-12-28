#!/usr/bin/env bash
# Downloads the models of PP-OCR that the image has, for tests and for servers without
# Docker: get-models.sh FOLDER
set -euo pipefail

folder=${1:?usage: get-models.sh FOLDER}
dockerfile=$(dirname "$0")/../Dockerfile
mkdir -p "$folder"
# Checksum, address and place of each file: what follows `ADD` is on three lines.
awk '/^ADD .*--checksum=sha256:/ { sub(/.*sha256:/, ""); sum = $1; getline; url = $1; getline; print sum, url, $1 }' "$dockerfile" |
  while read -r sum url place; do
    file=$folder/$(basename "$place")
    if ! sha256sum --check --status <<<"$sum  $file" 2>/dev/null; then
      curl --fail --silent --show-error --location --retry 5 --output "$file" "$url"
      sha256sum --check <<<"$sum  $file"
    fi
  done
