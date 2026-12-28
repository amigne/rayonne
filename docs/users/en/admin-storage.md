# Storage and keys

- [The keys](#the-keys)
- [Creating a recovery key](#creating-a-recovery-key)
- [Using S3 storage](#using-s3-storage)

Books and covers are encrypted before they are stored, on the disk of the server or in S3
storage. Records, annotations and the text extracted from the books are in the database,
which is not encrypted: protect the disk and the backups.

## The keys

| Key | Where it is | If it is lost |
|---|---|---|
| Master key | In `.env`, with a copy elsewhere | The recovery key can read everything again. Without a recovery key, all your books are lost |
| Recovery key, private part | Offline, never on the server | Nothing, as long as you have the master key |

If you lose both, your books are lost.

The recovery key is optional, and strongly advised. As long as there is none, the
administration page and the log of the server say so.

## Creating a recovery key

1. Preferably on another computer:

   ```bash
   docker run --rm --network none ghcr.io/amigne/rayonne rayonne generate-recovery-key
   ```

2. Keep the private key in at least two safe places, for example on paper and in a
   password manager.
3. On the server, add the line `RAYONNE_RECOVERY_PUBLIC_KEY=…` that is shown to `.env`,
   then run `docker compose up -d` again.

Books added from then on are protected by both keys. For older books, and to recover files
or change a key, follow the [procedures](../../encryption.md#procedures).

## Using S3 storage

Add this to `.env`, then run `docker compose up -d` again:

```bash
RAYONNE_S3_BUCKET=rayonne
RAYONNE_S3_REGION=eu-west-3
RAYONNE_S3_ENDPOINT=https://s3.eu-west-3.amazonaws.com
RAYONNE_S3_ACCESS_KEY_ID=
RAYONNE_S3_SECRET_ACCESS_KEY=
```

The keys of the provider must allow reading, writing and deleting the objects of this
bucket, and nothing else. Large files are sent in parts: the keys must also allow listing
and stopping these transfers, so that those which were interrupted leave nothing behind. See
[Large files in S3](../../encryption.md#large-files-in-s3). To move books that are already stored, see
[Move the files to S3](../../encryption.md#move-the-files-to-s3).
