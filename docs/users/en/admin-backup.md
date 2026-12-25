# Backing up, restoring, upgrading

- [Backing up](#backing-up)
- [Restoring](#restoring)
- [Upgrading](#upgrading)

Run all the commands in the folder that holds `docker-compose.yml`.

## Backing up

Three things are needed: the database, the files and the master key.

1. Stop Rayonne, so that the database and the files match:

   ```bash
   docker compose stop app worker
   ```

2. Copy the database and the files:

   ```bash
   docker compose exec -T db pg_dump -U rayonne -Fc rayonne > rayonne.dump
   docker compose run --rm --no-deps -T app tar -C /data/objects -c . > objects.tar
   ```

   With S3 storage, back up the bucket with the tools of your provider instead.

3. Start it again:

   ```bash
   docker compose start app worker
   ```

4. Copy `rayonne.dump` and `objects.tar` to another machine. Keep `.env`, which holds the
   master key, **apart from them**.

`objects.tar` is encrypted, but `rayonne.dump` holds the records and the text of the
books: protect it.

## Restoring

On a new server, or after emptying the former one:

1. Put `docker-compose.yml`, `.env`, `rayonne.dump` and `objects.tar` in a folder. In
   `.env`, give the version that made the backup with `RAYONNE_VERSION`.

2. Restore the database and the files:

   ```bash
   docker compose up -d --wait db
   docker compose exec -T db pg_restore -U rayonne -d rayonne --clean --if-exists < rayonne.dump
   docker compose run --rm --no-deps -T app tar -C /data/objects -x < objects.tar
   ```

3. Start Rayonne, then open a book to check:

   ```bash
   docker compose up -d
   ```

Try a restoration before you need one.

## Upgrading

1. Read the [notes of the release](https://github.com/amigne/rayonne/releases), then make
   a backup.
2. Change `RAYONNE_VERSION` in `.env`.
3. Download the new image and restart:

   ```bash
   docker compose pull
   docker compose up -d
   ```

The database is brought up to date at start. To go back to the previous version, the
backup has to be restored.
