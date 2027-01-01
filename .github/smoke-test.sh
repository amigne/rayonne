#!/usr/bin/env bash
# Starts a local image as docker-compose.yml does, signs in, and follows the guides for a
# backup, a restoration and a change of the master key.
# Usage: .github/smoke-test.sh TAG, for the image ghcr.io/amigne/rayonne:TAG
set -euo pipefail
cd "$(dirname "$0")/.."

export RAYONNE_VERSION=$1 RAYONNE_PORT=${RAYONNE_PORT:-18080}
export RAYONNE_ADMIN_EMAIL=smoke@example.org RAYONNE_ADMIN_PASSWORD=smoke-test-password
RAYONNE_MASTER_KEY=$(openssl rand -hex 32)
export RAYONNE_MASTER_KEY
files=$(mktemp -d)
url=http://127.0.0.1:$RAYONNE_PORT

# Its own project, so that it never touches a real one.
compose() { docker compose --env-file /dev/null -p rayonne-smoke-test "$@"; }
finish() {
  status=$?
  if [ $status -ne 0 ]; then compose logs --tail 50; fi
  compose down --volumes --timeout 5
  rm -rf "$files"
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

echo "Files read in a process of their own"
answer=$(printf hello | compose run --rm --no-deps -T app rayonne read-file text "" || true)
[ "$answer" = '{"code":null,"message":"not an EPUB"}' ]
answer=$(printf hello | compose run --rm --no-deps -T app rayonne read-file clean '["CBZ",{"all":false,"some":[],"just_look":false}]' | tail -c +9)
grep -q '"Format"' <<<"$answer"
python3 - "$files/comic.cbz" <<'PYTHON'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], 'w', zipfile.ZIP_LZMA) as comic:
    comic.writestr('1.png', 'first page')
PYTHON
read_comic() { compose run --rm --no-deps -T app rayonne read-file "$@" <"$files/comic.cbz"; }
[ "$(read_comic count "")" = 1 ]
[ "$(read_comic entry 0)" = "first page" ]
# A small image, whose codes jpegtran makes better.
python3 - "$files/comic.cbz" <<'PYTHON'
import base64, sys, zipfile
image = base64.b64decode("""
/9j/4AAQSkZJRgABAQEASABIAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcp
LDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIy
MjIyMjIyMjIyMjIyMjL/wAARCAAQABADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAA
AgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6
Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXG
x8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREA
AgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5
OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPE
xcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwD1/wD4Tvwf/wBDXof/AIMYf/iq3IJ4bq3i
uLeWOaCVA8ckbBldSMggjggjnNfAlfb/AIE/5J54a/7BVr/6KWgD/9k=
""")
with zipfile.ZipFile(sys.argv[1], 'w', zipfile.ZIP_STORED) as comic:
    comic.writestr('1.jpg', image)
    # It names the image, which then stays a JPEG one.
    comic.writestr('notes.txt', '1.jpg')
PYTHON
read_comic clean '["CBZ",{"all":false,"some":[],"just_look":false}]' >"$files/cleaned"
grep -aq '"compressed"' "$files/cleaned"

echo "Licences"
for file in rayonne/LICENSE rayonne/notices.txt rayonne/rust/COPYRIGHT.html poppler-utils/copyright; do
  compose run --rm --no-deps app test -s "/usr/share/doc/$file"
done
for name in svelte pdfjs-dist axum PP-OCRv6 invisible.ttf calibre_schema.sql languages.tsv; do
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
first_id() { grep -o '"\(id\|book_id\)":"[0-9a-f-]*"' | head -1 | cut -d\" -f4; }
sign_in() {
  local body="{\"email\":\"$RAYONNE_ADMIN_EMAIL\",\"password\":\"$RAYONNE_ADMIN_PASSWORD\"}"
  token=$(curl -fsS -H 'Content-Type: application/json' -d "$body" "$url/api/auth/login" |
    sed -n 's/.*"token":"\([0-9a-f]*\)".*/\1/p')
}
sign_in
library=$(curl -fsS -H "Authorization: Bearer $token" -H 'Content-Type: application/json' \
  -d '{"name":"Smoke test"}' "$url/api/libraries" | first_id)

echo "Worker"
grep -qx worker <<<"$(compose ps --status running --services)"

echo "Backup and restoration"
# The commands of docs/users/en/admin-backup.md.
book=$files/book.pdf
printf '%%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]>>endobj\ntrailer<</Root 1 0 R>>\n' >"$book"
id=$(curl -fsS -H "Authorization: Bearer $token" -F "file=@$book" \
  "$url/api/libraries/$library/books" | first_id)
# The server starts itself again to read this one.
python3 - "$files/book.epub" <<'PYTHON'
import sys, zipfile
container = '<container><rootfiles><rootfile full-path="a.opf"/></rootfiles></container>'
container = container.replace('<container>', '<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">')
package = '<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
package += '<dc:title>Read apart</dc:title></metadata><manifest/><spine/></package>'
with zipfile.ZipFile(sys.argv[1], 'w') as epub:
    epub.writestr('META-INF/container.xml', container)
    epub.writestr('a.opf', package)
PYTHON
added=$(curl -fsS -H "Authorization: Bearer $token" -F "file=@$files/book.epub" \
  "$url/api/libraries/$library/books")
grep -q '"title":"Read apart"' <<<"$added"
opens_book() {
  for _ in $(seq 60); do
    if curl -fsS "$url/api/health" >/dev/null 2>&1; then break; fi
    sleep 1
  done
  sign_in
  curl -fsS -H "Authorization: Bearer $token" "$url/api/books/$id/formats/PDF" | cmp - "$book"
}
opens_book
compose stop app worker
compose exec -T db pg_dump -U rayonne -Fc rayonne >"$files/rayonne.dump"
compose run --rm --no-deps -T app tar -C /data/objects -c . >"$files/objects.tar"
compose down --volumes
compose up -d --wait db
compose exec -T db pg_restore -U rayonne -d rayonne --clean --if-exists <"$files/rayonne.dump"
compose run --rm --no-deps -T app tar -C /data/objects -x <"$files/objects.tar"
compose up -d app worker
opens_book

echo "Change of the master key"
# As in docs/encryption.md.
RAYONNE_NEW_MASTER_KEY=$(openssl rand -hex 32)
export RAYONNE_NEW_MASTER_KEY
change_key() { compose run --rm -T -e RAYONNE_NEW_MASTER_KEY app rayonne rotate-master-key; }
if change_key; then echo "The server still runs"; exit 1; fi
compose stop app worker
change_key
if compose run --rm -T app rayonne; then echo "The former key starts the server"; exit 1; fi
export RAYONNE_MASTER_KEY=$RAYONNE_NEW_MASTER_KEY
compose up -d app worker
opens_book
echo "All good"
