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
   (umask 077 && docker compose exec -T db pg_dump -U rayonne -Fc rayonne > rayonne.dump)
   docker compose run --rm --no-deps -T app tar -C /data/objects -c . > objects.tar
   ```

   With S3 storage, back up the bucket with the tools of your provider instead.

3. Start it again:

   ```bash
   docker compose start app worker
   ```

4. Copy `rayonne.dump` and `objects.tar` to another machine. Keep `.env`, which holds the
   master key, **apart from them**. After a
   [change of the master key](../../encryption.md#change-the-master-key), older backups still need the
   former one: keep it with their date.

`objects.tar` is encrypted, but `rayonne.dump` holds the records and the text of the
books: protect it.

## Restoring

1. Put `docker-compose.yml`, `.env`, `rayonne.dump` and `objects.tar` in a folder of the
   server. In `.env`, give the version that made the backup with `RAYONNE_VERSION`, and the master
   key of that time with `RAYONNE_MASTER_KEY`.

2. If Rayonne has already run on this server, empty it. **This deletes all its books and its
   database for good**: first check that you have the two files of the backup.

   ```bash
   docker compose down --volumes
   ```

3. Restore the database and the files:

   ```bash
   docker compose up -d --wait db
   docker compose exec -T db pg_restore -U rayonne -d rayonne --clean --if-exists < rayonne.dump
   docker compose run --rm --no-deps -T app tar -C /data/objects -x < objects.tar
   ```

   With S3 storage, leave the last command out. Give the bucket the content that it had when the
   backup was made, with the tools of your provider. Files that were added since then do no harm.

4. Start Rayonne, then open a book to check:

   ```bash
   docker compose up -d
   ```

Try a restoration on another machine before you need one. With S3 storage, **never do it with the
bucket that Rayonne uses**: copy the backup of the bucket into another one, and give its name with
`RAYONNE_S3_BUCKET` in the `.env` of that machine before you start anything. What is deleted during
the trial would otherwise be deleted for everyone.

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
