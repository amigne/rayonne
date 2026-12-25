# Installing and upgrading

Images for `linux/amd64` and `linux/arm64` are published at
`ghcr.io/amigne/rayonne`. Docker takes the right one by itself, and nothing is
compiled on the server.

There is no image before the first release. Until then, build it from the sources
(see below).

## Installing

Only `docker-compose.yml` and a file named `.env` next to it are needed.

```bash
curl -fO https://raw.githubusercontent.com/amigne/rayonne/master/docker-compose.yml
```

`.env`:

```bash
# Create it with `openssl rand -hex 32`, and keep a copy elsewhere: without it, the
# stored books cannot be read.
RAYONNE_MASTER_KEY=
# The version to run.
RAYONNE_VERSION=1.0.0
# The first account, a global administrator. Can be removed once it exists.
RAYONNE_ADMIN_EMAIL=
RAYONNE_ADMIN_PASSWORD=
```

Then:

```bash
docker compose up -d
```

Rayonne answers on port 8080, or `RAYONNE_PORT`. Without `RAYONNE_VERSION`, the
latest version runs. Create a recovery key too: see
[encryption.md](encryption.md).

## Backups

Three things are needed to restore Rayonne, preferably from the same moment:

- the database: `docker compose exec -T db pg_dump -U rayonne -Fc rayonne > rayonne.dump`
- the files, in the volume `objects`, unless they are in an S3 bucket;
- the master key, kept apart from the rest.

## Upgrading

1. Read the notes of the release, and make a backup.
2. Change `RAYONNE_VERSION` in `.env`.
3. Download the image and restart:

```bash
docker compose pull && docker compose up -d
```

The database is brought up to date when the server starts. There is no way back:
to return to the previous version, restore the backup.

`docker-compose.yml` changes at times. The notes of the release say when to
download it again.

### Databases created before the first release

The comments of the first migrations were translated just before the first release.
Their statements are the same, but a server refuses to start with a database that
applied the former files. To update such a database:

1. Stop the server, and make a backup of the database.
2. Run `rayonne update-migrations`, with the settings of the server. With Docker:
   `docker compose run --rm app rayonne update-migrations`. From the sources:
   `cargo run -- update-migrations`, in `backend/`.
3. Start the server.

The command only accepts the exact files that were translated. It changes nothing if
another migration differs, and can be run again without harm.

## Building from the sources

```bash
docker compose -f docker-compose.yml -f docker-compose.build.yml up --build
```

The versions of the tools are set in the `Dockerfile` and `frontend/package.json`,
and those of the libraries in the two lock files. The build fails rather than
taking others. Debian packages are the current ones of the release.

## Releasing (maintainers)

The file `VERSION` decides the version, with a suffix such as `-dev` during
development. To change it:

1. Write the new version in `VERSION`, `backend/Cargo.toml` and
   `frontend/package.json`.
2. Run `cargo update --workspace --offline` in `backend/`, which copies it to
   `Cargo.lock`.
3. Run `.github/check-version.sh`, as CI does, and merge.

To release it, once CI is green, tag that commit:
`git tag v1.0.0 && git push origin v1.0.0`.

The `Image` workflow checks that the tag is exactly the version, builds the image on a
machine of each architecture, starts it, signs in, and publishes `1.0.0`, one tag
for both. `latest` follows the highest version, but not previews such as
`v1.1.0-rc.1`.

After the very first publication, make the package public: GitHub creates it
private, under *Packages → rayonne → Package settings*.

Pull requests go through the same build and test, without publishing.
