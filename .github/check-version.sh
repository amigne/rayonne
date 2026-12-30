#!/usr/bin/env bash
# Checks that the packages, and the tag if any, have the version of `VERSION`.
# Usage: .github/check-version.sh [vVERSION]
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(cat VERSION)
status=0
check() {
  if [ "$2" != "$version" ]; then
    echo "$1 has version '$2' instead of '$version'"
    status=1
  fi
}

# Prints the version that follows the name of the package.
cargo_version() { awk '/^name = "rayonne"$/ { getline; gsub(/version = |"/, ""); print }' "$1"; }

if ! grep -qxE '(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*)){2}(-[0-9A-Za-z.-]+)?' <<<"$version"; then
  echo "VERSION does not hold a semantic version: '$version'"
  status=1
fi
check backend/Cargo.toml "$(cargo_version backend/Cargo.toml)"
check backend/Cargo.lock "$(cargo_version backend/Cargo.lock)"
check frontend/package.json "$(sed -n 's/^  "version": "\(.*\)",$/\1/p' frontend/package.json)"
# People install the version that the guides name: a release needs its own.
if [[ $version != *-* ]]; then
  for language in en fr; do
    guide=docs/users/$language/admin-installation.md
    check "$guide" "$(sed -n 's|.*/rayonne/v\(.*\)/docker-compose.yml$|\1|p' "$guide")"
    check "$guide, for RAYONNE_VERSION," \
      "$(sed -n 's|.*echo "RAYONNE_VERSION=\(.*\)" >> .env$|\1|p' "$guide")"
  done
fi
# The image is built with the Rust of the checks.
rust=$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)
if [ -z "$rust" ] || ! grep -q "^FROM rust:$rust-" Dockerfile; then
  echo "Dockerfile does not have the version of Rust of rust-toolchain.toml: '$rust'"
  status=1
fi
if [ $# -gt 0 ]; then check "The tag $1" "${1#v}"; fi

if [ $status -eq 0 ]; then echo "Version $version everywhere"; fi
exit $status
