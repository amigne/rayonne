# Deployment

Images for `linux/amd64` and `linux/arm64` are published at
`ghcr.io/amigne/rayonne`. Docker takes the right one by itself, and nothing is
compiled on the server.

The guides for administrators explain how to
[install and configure](users/en/admin-installation.md) Rayonne, and how to
[back it up, restore it and upgrade it](users/en/admin-backup.md). This page has the
rest.

## HTTPS

Rayonne speaks plain HTTP. Put a proxy such as Caddy, nginx or Traefik in front of it
to serve it over HTTPS, and have it add `Strict-Transport-Security`. Rayonne sends the
other security headers itself, among which `Content-Security-Policy`: the proxy must
not replace them. Other sites cannot show Rayonne in a frame.

Rayonne closes a connection that is not used, or whose client reads nothing, after five minutes. It has
2,000 at most: the others wait. If the system allows few open files, it has fewer, and says so in its log
when it starts: raise the hard limit, with `ulimits: nofile` in Compose. If anyone on the Internet can reach your server, have the proxy limit the
connections of each address.

## Upgrading

The database is brought up to date when the server starts. `docker-compose.yml` changes
at times: the notes of the release say when to download it again.

`RAYONNE_WEBDAV_MAX_BYTES` is no longer used, and can be removed from the settings: imports have
no size limit.

### Databases created before the first release

The first release creates its database with a migration that stands for the 50 that made
it until then, and for what was added last. A server refuses to start with a database that
applied the former ones. To update such a database, without losing anything:

1. Start the last version from before that change once: commit `9d2c922`. It applies the former
   migrations that are missing.
2. Stop the server and the worker, and make a backup of the database.
3. With the new version, run `rayonne update-migrations`, with the settings of the server. With
   Docker: `docker compose run --rm app rayonne update-migrations`. From the sources:
   `cargo run -- update-migrations`, in `backend/`.
4. Start the server.

The command adds the tables and columns that are missing, and changes the list of the migrations
that were applied. It refuses a database that applied others, or only some, and can be run again
without harm. A database created from the sources on 27 or 28 December 2026 may be refused: create it
again.

### Volumes from before 0.0.0

Rayonne runs in its container as the user `rayonne` (10001), without privileges.
Images built from the sources before 0.0.0 ran as `root`, who owns the files of their
volume. Give them to the new user once, with the server stopped:

```bash
docker compose down
docker compose run --rm --no-deps --user root --cap-add CHOWN --cap-add DAC_READ_SEARCH \
  app chown -R rayonne:rayonne /data/objects
docker compose up -d
```

A folder of the server used instead of a volume, and that of `RAYONNE_CALIBRE_DIR`,
must be open to this user too: to read, and also to write for the stored files.

## Memory and temporary files

Files are received, encrypted, stored and sent in pieces: the memory needed does not depend on
their size. Measured with a PDF of 1 GiB, imported from a folder and then read, for the server
alone, without the database or the models for the search and the scans:

| | Memory of the server |
|---|---|
| Doing nothing | 21 MiB |
| Importing the file, on the local disk | 23 MiB |
| Importing the file, in S3 | 55 MiB |
| Reading its text, pages and chapters in the background | 23 MiB, or 58 MiB from S3 |
| Receiving the file from a browser | 108 MiB |

Files up to 64 MiB can be held whole in memory, by each of the tasks that work in the
background, and for each file that someone sends, six at once for
one person and four for their programs: count 1 GiB for the server, and more if many people do so at once. Making a file smaller, or adding text to a scanned PDF, can
take more than twice the size of the file, up to 512 MiB, and more for very large images. This is
done in processes of their own: when no memory is left, the system stops them before the server.

EPUB files, comics and covers are read in processes of their own, four at once for those that people
send. Each needs little for usual files, and stops at 2 GB beyond the size of the file for one made to take more.

Beyond 64 MiB, files are in the temporary folder while they are used: `/tmp`, or that of
`TMPDIR`. With Docker, it is in the container, on the disk of Docker: mount a folder on `/tmp`
of `app` and `worker` to use another one, that the user 10001 can write in. **Give it room for several times your largest file**: an import, each task in the
background and each upload can have one. The parts that were read of the comics that are open are
there too: 1 GiB at most for all of them, or one comic if it is larger. So are their pages larger than
16 MiB until they are sent, 192 MiB for each person and as much for their programs, and the long answers that a slow client
has not read yet: in all, up to about 1 GiB for one person. No answer stays there for more than an hour. Tasks and
uploads stop when less than 256 MiB are free there, and slow clients then have a minute to read an answer.
It should be on a disk: when it is in memory (`tmpfs`), files are too. They are not encrypted there, see
[encryption.md](encryption.md#limits).

## Scanned pages

The server, or the `worker` of `docker-compose.yml`, reads the pages that are only images with
Tesseract, one at a time and with a low priority. Set `RAYONNE_OCR_PAGES` in `.env` to read more at
once, each one with a processor of its own. [search.md](search.md#scanned-pages) tells what this
needs, and how to add languages.

A second and slower engine, PP-OCR, reads again the pages that Tesseract could not read well. It is in
the image, and needs about 350 MB of memory while it works. Set `RAYONNE_PPOCR=off` in `.env` to do
without it, or `RAYONNE_PPOCR_THREADS` to give it more processors.

## Building from the sources

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml up --build
```

The versions of the tools are set in the `Dockerfile` and `frontend/package.json`,
and those of the libraries in the two lock files. The build fails rather than
taking others. Debian packages are the current ones of the release.

Images are named with their digest, so that the same sources always use the same ones, for
both architectures. Dependabot proposes their updates and those of the actions of CI every
week, in pull requests to `dev`: see `.github/dependabot.yml`. Those of the tools and of the
services of CI are in `docker/Dockerfile`. When it changes an image that is also
named in `.github/workflows/ci.yml`, such as `pgvector` of `docker-compose.yml` and `versitygw`,
or in the first line of the `Dockerfile`, change it there too: a check compares them.

## Releasing (maintainers)

The file `VERSION` decides the version, with a suffix such as `-dev` during
development. To change it:

1. Write the new version in `VERSION`, `backend/Cargo.toml` and
   `frontend/package.json`.
2. Run `cargo update --workspace --offline` in `backend/`, which copies it to
   `Cargo.lock`.
3. Run `.github/check-version.sh`, as CI does, and merge.

To release it:

1. Merge `dev-X.Y.Z` into `dev` with a pull request. Merge the updates of images that wait
   there too: that of Debian has the last security corrections.
2. In `dev`, remove the suffix of the version as above. In `CHANGELOG.md`, replace *Unreleased* with
   the version and the date, change the sentence below it, and make its link at the end lead to the
   release. In `docs/users/*/admin-installation.md`, write the version
   in the address of `docker-compose.yml` and in `RAYONNE_VERSION`: `check-version.sh` compares
   them.
3. Merge `dev` into `master` with a pull request.
4. Once CI is green on `master`, tag that commit:
   `git fetch origin && git tag v1.0.0 origin/master && git push origin v1.0.0`.
5. The very first time, once the image is published, make the package public, under *Packages →
   rayonne → Package settings*: GitHub creates it private, and nobody else could install it.
6. Once the image is published, create the release of this tag on GitHub, with the part of
   `CHANGELOG.md` about it. Say if `docker-compose.yml` has to be downloaded again.
7. In `dev`, start the next version: `VERSION` and the same files with its number and `-dev`, and a
   new *Unreleased* section in `CHANGELOG.md`. Then create `dev-X.Y.Z` from it.

The `Image` workflow checks that the tag is exactly the version and on a commit of `master`, builds the image on a
machine of each architecture, starts it, signs in, and publishes `1.0.0`, one tag
for both. `latest` follows the highest version, but not previews such as
`v1.1.0-rc.1`.


Pull requests go through the same build and test, without publishing.
