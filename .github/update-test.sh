#!/usr/bin/env bash
# Updates a server of the last release, with data, to a local image. What people see of their data
# must stay the same.
# Usage: .github/update-test.sh TAG, for the image ghcr.io/amigne/rayonne:TAG
set -euo pipefail
cd "$(dirname "$0")/.."

# The last version that was published before the one of the sources.
version=$(sed 's/-.*//' VERSION)
former=$(sed -n 's/^## \[\([0-9][0-9.]*\)\] .*/\1/p' CHANGELOG.md | grep -vxF "$version" | head -1)

export RAYONNE_VERSION=$former RAYONNE_PORT=${RAYONNE_PORT:-18081}
export RAYONNE_ADMIN_EMAIL=update@example.org RAYONNE_ADMIN_PASSWORD=update-test-password
RAYONNE_MASTER_KEY=$(openssl rand -hex 32)
export RAYONNE_MASTER_KEY
files=$(mktemp -d)

# Its own project, so that it never touches a real one.
compose() { docker compose --env-file /dev/null -p rayonne-update-test "$@"; }
finish() {
  status=$?
  if [ $status -ne 0 ]; then compose logs --tail 50; fi
  compose down --volumes --timeout 5
  rm -rf "$files"
  exit $status
}
trap finish EXIT

data() { .github/update_data.py "$1" "$RAYONNE_PORT" "$files/data.json"; }

echo "Version $former, with data"
compose up -d app worker
data fill
# The worker of the former version ends what it does, and nothing changes any more.
compose stop worker
data keep
compose stop app

echo "Update to the image $1"
export RAYONNE_VERSION=$1
compose up -d app
data compare
compose up -d worker
sleep 5
grep -qx worker <<<"$(compose ps --status running --services)"
echo "All good"
