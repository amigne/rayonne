# File encryption

Books and covers are encrypted before they are written to disk or S3. This document describes the keys, the procedures, and the stored format.

- [Keys](#keys)
- [Procedures](#procedures)
- [Format](#format)
- [Limits](#limits)

## Keys

| Key | Where it is | What it does |
|---|---|---|
| Object key | In the header of each object, wrapped | Encrypts one object. Random, never reused. |
| Master key | `RAYONNE_MASTER_KEY` on the server | Wraps the object keys. Also encrypts the secret settings and the secrets of authenticator apps in the database. |
| Recovery public key | `RAYONNE_RECOVERY_PUBLIC_KEY` on the server | Wraps the object keys a second time. Cannot decrypt anything. |
| Recovery private key | Offline, never on the server | Opens the files if the master key is lost. |

**Without a recovery key, losing the master key means losing every file.** Files are then stored in version 3 of the format, which has no second envelope. The server says so in its log each time it starts, and in the administration page.

Without either key, all books and covers are lost, as are the secret settings and the secrets of authenticator apps. The database keeps the rest: records, accounts, notes and the text extracted for the search. With the recovery key, only these secrets are lost.

Recovery needs three things: the recovery private key, the stored objects, and the database. Back up the last two together.

## Procedures

The commands use the same environment variables as the server. With Docker, run them in the folder of `docker-compose.yml`, which gives them the settings, the database and the files of the server:

| Command | With Docker |
|---|---|
| `rayonne generate-recovery-key` | `docker run --rm --network none ghcr.io/amigne/rayonne rayonne generate-recovery-key` |
| `rayonne upgrade-files` | `docker compose run --rm app rayonne upgrade-files` |
| `rayonne recover-files` | `docker compose run --rm app rayonne recover-files` |
| `rayonne rotate-master-key` | `docker compose run --rm -e RAYONNE_NEW_MASTER_KEY app rayonne rotate-master-key` |

**Stop the server and the worker before the ones that change files**: `docker compose stop app worker`. A file stored in the meantime would keep the former key. The commands refuse to work while one of them runs, and none of them starts before the command is done. Then start both with `docker compose up -d`, which also takes the changes of `.env`.

[Backing up](users/en/admin-backup.md#backing-up) gives the commands for a backup.

Each can be run again if it was interrupted: files already done are skipped. A file that cannot be processed is reported and left as it was, and the command ends with an error.

### Set up a recovery key

1. On a computer other than the server, preferably offline:

   ```bash
   rayonne generate-recovery-key
   ```
2. Keep the private key (64 hexadecimal characters) in at least two safe places, for example on paper and in a password manager.
3. Add the `RAYONNE_RECOVERY_PUBLIC_KEY=…` line to the configuration of the server and restart it. New files are now recoverable.
4. Stop the server and the worker, back up the stored objects, and convert the older files:

   ```bash
   rayonne upgrade-files
   ```

   This makes them recoverable too.
5. Start the server and the worker.

Test the key before you rely on it: follow the next section on a **copy** of the database and of the objects.

### Wrong master key at start

The server and the worker do not start with another master key than that of the data, and change nothing. The message says why:

- **The key is not the right one.** Set the key that was used until now. A backup needs the key that was used when it was made.
- **A change of the key was interrupted.** Some files need the former key, and others the new one. Run the same command again, `rotate-master-key` or `recover-files`, with the same keys. `rotate-master-key` refuses another new key than that of the first time.

A database that comes from a version without this check gets it at its first start, if the key opens most of its files, or its secrets when it has no file yet.

### Recover files after losing the master key

The recovery private key is needed for the time of the command. Prefer a trusted computer that can reach the database and the objects over the server itself.

1. Stop the server and the worker, and back up the database and the objects.
2. Choose a new master key and set it as `RAYONNE_MASTER_KEY`:

   ```bash
   openssl rand -hex 32
   ```
3. Run the command. It waits for the private key: paste it, then press Enter and Ctrl+D.

   ```bash
   rayonne recover-files
   ```

   It protects each file with the new master key, after comparing it with the SHA-256 recorded in the database when there is one.
4. Set the new `RAYONNE_MASTER_KEY` on the server, then start it and the worker.
5. Enter the secret settings again (API keys, mail password). They are encrypted with the lost master key only; the command lists them.
6. Help those who use an authenticator app, whose accounts the command lists: their secrets were also encrypted with the lost master key only. They sign in with a [recovery code](account-security.md#two-factor-authentication), then turn the second factor off and on again. Those who have no recovery code left need [this SQL command](users/en/admin-troubleshooting.md#turning-off-someones-two-factor-authentication). Imports in progress from a WebDAV server or Nextcloud ask for their access again.
7. Create a new recovery key, since the private key has been used, and set it up as described above. `upgrade-files` replaces the envelope of every file.

### Change the master key

1. Stop the server and the worker, and back up the database and the objects.
2. Create the new key, and copy it to a safe place at once. Leave the current one in `RAYONNE_MASTER_KEY`:

   ```bash
   export RAYONNE_NEW_MASTER_KEY=$(openssl rand -hex 32)
   echo $RAYONNE_NEW_MASTER_KEY
   ```
3. Run the command:

   ```bash
   rayonne rotate-master-key
   ```
4. When it says to set the new key, do so in `RAYONNE_MASTER_KEY`, forget the other variable with `unset RAYONNE_NEW_MASTER_KEY`, and start the server and the worker. If it says that the change is not finished, keep both keys and run it again.

It lists the files that it could not protect, such as those missing from the storage, and the secrets that were already lost with an older key. Neither stops the change. Keep the former key as long as such files matter to you: it alone, or the recovery key, opens them if they are found again.

The contents are not encrypted again, only the object keys are wrapped again, except for files in version 1, which are converted to a newer version. Someone who has both the old master key and an old copy of the objects can still read that copy.

Backups made before the change still need the former key: keep it for as long as you keep them.

### Move the files to S3

Files are stored on the local disk (`RAYONNE_STORAGE_DIR`), or in an S3-compatible bucket as soon as `RAYONNE_S3_BUCKET` is set. `.env.example` lists the settings. The bucket only receives encrypted files, under neutral names.

Names and encryption are the same in both places. To move existing files:

1. Stop the server and the worker.
2. With Docker, get the files out of their volume. Otherwise, they are in `RAYONNE_STORAGE_DIR`:

   ```bash
   mkdir objects
   docker compose run --rm --no-deps -T app tar -C /data/objects -c . | tar -C objects -x
   ```
3. Copy them to the root of the bucket and keep their names, for example with `aws s3 sync ./objects s3://<bucket>/`. Add `--endpoint-url` if the provider is not AWS.
4. Set the `RAYONNE_S3_*` variables, keep the same `RAYONNE_MASTER_KEY`, and start the server and the worker.
5. Once books open again, delete the folder `objects`.

### Large files in S3

Objects of 16 MiB or more are sent in parts of this size (*multipart upload*), up to 160 GB. The object only appears once all the parts are there. When a transfer fails, the server stops it, which removes its parts. If the server itself was stopped in the middle, it removes later the transfers that began more than two days before: it looks for them when it starts, then every six hours. It only touches those whose names are of the form that it gives.

For this, the credentials need these rights in addition to reading, writing and deleting objects: `s3:AbortMultipartUpload` and `s3:ListBucketMultipartUploads` in the vocabulary of AWS. Without the second one, the log has a warning and interrupted transfers stay in the bucket, where they can be billed. A rule of the bucket that removes them after a few days does the same.

On the local disk, a file is written under a name that ends with `.tmp`, then renamed. What a stop left is removed in the same way.

## Format

All integers are big-endian. `||` is concatenation. *Name* is the name of the object in storage, in ASCII. AES-256-GCM uses 12-byte nonces and 16-byte tags, and the tag follows the ciphertext.

### Version 2

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | Version: `2` |
| 1 | 8 | Recovery key identifier: first 8 bytes of the SHA-256 of the public key |
| 9 | 1120 | X-Wing ciphertext |
| 1129 | 48 | Object key, wrapped for the recovery key |
| 1177 | 12 | Nonce of the next field, random |
| 1189 | 48 | Object key, wrapped with the master key |
| 1237 | | Chunks |

**Recovery envelope.** [X-Wing](https://datatracker.ietf.org/doc/draft-connolly-cfrg-xwing-kem/) combines X25519 and ML-KEM-768 (FIPS 203), so it holds as long as one of the two does. The private key is the 32-byte X-Wing seed, the public key is 1216 bytes, written in base64. The shared secret is the AES-256-GCM key, used once with an all-zero nonce. Associated data: `rayonne object v2 recovery || name`.

**Master envelope.** AES-256-GCM with the master key. Associated data: `rayonne object v2 master || name || bytes 1 to 1176`. An altered recovery envelope is therefore noticed whenever the file is read, not on the day it is needed.

**Chunks.** The content is cut into chunks of 65,536 bytes; the last one may be shorter, and is empty only if the content is. Each is encrypted with the object key and no associated data. This is the STREAM construction. The nonce is:

```
3 zero bytes || position of the chunk (8 bytes, from 0) || 1 for the last chunk, 0 for the others
```

The nonces never repeat because each object has its own key.

What this detects:

| Change | Detected by |
|---|---|
| Altered byte | The tag of the envelope or chunk |
| Reordered, repeated or missing chunk | The position in the nonce |
| Truncated or extended object | The last-chunk byte of the nonce |
| Two objects swapped | The name in the associated data |

**Reading a part.** The PDF reader asks only for the bytes that the pages shown need. The server reads the header and the chunks around these bytes, and checks each chunk with its position. A change elsewhere in the object is only noticed when that part is read.

Changing the master key rewrites bytes 1177 to 1236. Changing the recovery key rewrites bytes 1 to 1236.

### Version 3

For files when no recovery key is set up.

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | Version: `3` |
| 1 | 12 | Nonce of the next field, random |
| 13 | 48 | Object key, wrapped with the master key |
| 61 | | Chunks |

**Master envelope.** AES-256-GCM with the master key. Associated data: `rayonne object v3 master || name`.

**Chunks.** The same as in version 2, so the same changes are detected and a part can be read alone. When a recovery key is set up later, `upgrade-files` replaces the header by one of version 2 and copies the chunks as they are, after it checked them.

Changing the master key rewrites bytes 1 to 60.

### Version 1

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | Version: `1` |
| 1 | 12 | Nonce of the next field, random |
| 13 | 48 | Object key, wrapped with the master key |
| 61 | 12 | Nonce of the content, random |
| 73 | | Content, encrypted in one piece |

There is no associated data, so swapped objects are not detected. This version is still written for the secret settings. Files that were stored without a recovery key before version 3 have it, and can still be read.

It can only be decrypted whole, in memory, so opening a PDF downloads all of it first. `upgrade-files` and `rotate-master-key` convert these files.

### Secrets of authenticator apps

They are in `totp_secret` and `totp_pending_secret` of the table `users`, as `v1:` followed by the Base64 of a random 12-byte nonce, the ciphertext and the tag. The plaintext is the secret in Base32. Key: the master key. Associated data: `rayonne totp secret v1 ` with its final space, then the 16 bytes of the identifier of the account, so a secret copied to another account does not open.

When it starts, the server encrypts the secrets stored before this format, all of them or none.

### Check of the master key

It is in `proof` of the table `master_key_check`: a random 12-byte nonce, the ciphertext and the tag. The plaintext is `rayonne`, and the associated data `rayonne master key check v1`. It opens with the master key only, and tells nothing about it. `changing` is true while a command changes the key, and `new_proof` is then the same check for the new key of `rotate-master-key`.

### Test files

`backend/testdata/object-v1.bin`, `object-v2.bin` and `object-v3.bin` were made from this description by separate Python programs using OpenSSL. They contain `The Count of Monte Cristo`. The name is `0123456789abcdef`, the master key 32 bytes `07`, and the recovery private key 32 bytes `09`. `totp-secret-v1.txt` was made the same way, for the account whose identifier is 16 bytes `01`.

## Limits

- **The format has not been reviewed by a cryptographer.** Have it reviewed before converting files you cannot replace.
- X25519 and AES-GCM come from RustCrypto and Dalek libraries that have been audited in earlier versions. The `x-wing` and `ml-kem` crates have not been audited. Both are standard algorithms: another implementation can replace them without changing the stored files.
- Anyone with the public key can create an object that the recovery key opens. This is why `recover-files` checks the SHA-256 from the database. Covers have none recorded.
- Damage late in a large file is found while it is being sent. The download then breaks off instead of ending normally.
- Files are encrypted and decrypted in pieces. What needs a whole file, such as the tools for PDF, archives and the check of an upload, has it in memory up to 64 MiB. A larger one is **written unencrypted in the temporary folder** (`TMPDIR`), readable by the server only and without a name, so that nothing is left of it when it is closed or when the server stops. Only the database of an export and the files of an import have a name there (`rayonne-export-*`, `rayonne-import-*`, `rayonne-webdav-*`) until they are done. An import also has the file that it receives there. So do the comics that are being read, whatever their size, with only the parts that were read, and the long answers that a slow client has not read yet, such as lists, notes, pages and covers. If this matters to you, put this folder on an encrypted disk.
- Names, sizes and dates of objects are not hidden, nor is anything in the database other than the secret settings and the secrets of authenticator apps. This includes the [text extracted for the search](search.md#decisions).
