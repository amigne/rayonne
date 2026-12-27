#!/usr/bin/env bash
# Starts a local image as docker-compose.yml does, and signs in.
# Usage: .github/smoke-test.sh TAG, for the image ghcr.io/amigne/rayonne:TAG
set -euo pipefail
cd "$(dirname "$0")/.."

export RAYONNE_VERSION=$1 RAYONNE_PORT=${RAYONNE_PORT:-18080}
export RAYONNE_ADMIN_EMAIL=smoke@example.org RAYONNE_ADMIN_PASSWORD=smoke-test-password
RAYONNE_MASTER_KEY=$(openssl rand -hex 32)
export RAYONNE_MASTER_KEY
url=http://127.0.0.1:$RAYONNE_PORT

# Its own project, so that it never touches a real one.
compose() { docker compose --env-file /dev/null -p rayonne-smoke-test "$@"; }
finish() {
  status=$?
  if [ $status -ne 0 ]; then compose logs --tail 50; fi
  compose down --volumes --timeout 5
  exit $status
}
trap finish EXIT

echo "Programs of the image"
# The loader complains here if the C library is older than expected.
errors=$(compose run --rm --no-deps app rayonne generate-recovery-key 2>&1 >/dev/null | grep "required by" || true)
if [ -n "$errors" ]; then echo "$errors"; exit 1; fi
compose run --rm --no-deps app sh -c 'pdftotext -v 2>&1 | head -1; qpdf --version | head -1; uname -m'
for language in deu eng fra ita osd spa; do
  grep -qx $language <<<"$(compose run --rm --no-deps app tesseract --list-langs)"
done

echo "Models that read difficult pages"
# A small white page has no line.
page() { printf 'P5\n64 64\n255\n'; head -c 4096 /dev/zero | tr '\0' '\377'; }
read_page() { compose run --rm --no-deps -T app rayonne read-page /usr/share/rayonne/pp-ocr; }
[ "$(page | read_page)" = '{"width":64,"height":64,"lines":[]}' ]

echo "Licences"
for file in rayonne/LICENSE rayonne/notices.txt rayonne/rust/COPYRIGHT.html poppler-utils/copyright; do
  compose run --rm --no-deps app test -s "/usr/share/doc/$file"
done
for name in svelte pdfjs-dist axum PP-OCRv6 invisible.ttf; do
  compose run --rm --no-deps app grep -q "$name" /usr/share/doc/rayonne/notices.txt
done

echo "User of the image"
[ "$(compose run --rm --no-deps app id -u)" = 10001 ]

echo "Volume of an older image"
as_root() { compose run --rm --no-deps --user root --cap-add CHOWN --cap-add DAC_READ_SEARCH app "$@"; }
as_root sh -c 'chown -R root:root /data/objects && install -d -m 755 /data/objects/ab'
if compose run --rm --no-deps app touch /data/objects/ab/new 2>/dev/null; then exit 1; fi
# As in docs/deployment.md.
as_root chown -R rayonne:rayonne /data/objects
compose run --rm --no-deps app touch /data/objects/ab/new

echo "Server"
compose up -d app worker
for _ in $(seq 60); do
  if curl -fsS "$url/api/health" 2>/dev/null; then break; fi
  sleep 1
done
echo
grep -q '"database":"up"' <<<"$(curl -fsS "$url/api/health")"
grep -q '<div id="app"' <<<"$(curl -fsS "$url/")"
grep -qi '^content-security-policy: .*sha256-' <<<"$(curl -fsS -D - -o /dev/null "$url/")"

echo "Sign-in"
body="{\"email\":\"$RAYONNE_ADMIN_EMAIL\",\"password\":\"$RAYONNE_ADMIN_PASSWORD\"}"
token=$(curl -fsS -H 'Content-Type: application/json' -d "$body" "$url/api/auth/login" |
  sed -n 's/.*"token":"\([0-9a-f]*\)".*/\1/p')
curl -fsS -H "Authorization: Bearer $token" -H 'Content-Type: application/json' \
  -d '{"name":"Smoke test"}' "$url/api/libraries" >/dev/null

echo "Worker"
grep -qx worker <<<"$(compose ps --status running --services)"
echo "All good"
