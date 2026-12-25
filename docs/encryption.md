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

**Without a recovery key, losing the master key means losing every file.** Files are then stored in version 1 of the format, which has no second envelope.

Recovery needs three things: the recovery private key, the stored objects, and the database. Back up the last two together.

## Procedures

The commands use the same environment variables as the server. Stop the server before the ones that change files. Each can be run again if it was interrupted: files already done are skipped. A file that cannot be processed is reported and left as it was, and the command ends with an error.

### Set up a recovery key

1. On a computer other than the server, preferably offline:

   ```bash
   rayonne generate-recovery-key
   ```

   With Docker: `docker run --rm --network none <image> rayonne generate-recovery-key`.
2. Keep the private key (64 hexadecimal characters) in at least two safe places, for example on paper and in a password manager.
3. Add the `RAYONNE_RECOVERY_PUBLIC_KEY=…` line to the configuration of the server and restart it. New files are now recoverable.
4. Back up the stored objects, stop the server, and convert the older files:

   ```bash
   rayonne upgrade-files
   ```

   This rewrites them in version 2. Releases of Rayonne that only know version 1 can no longer read them.
5. Start the server.

Test the key before you rely on it: follow the next section on a **copy** of the database and of the objects.

### Recover files after losing the master key

The recovery private key is needed for the time of the command. Prefer a trusted computer that can reach the database and the objects over the server itself.

1. Stop the server and back up the database and the objects.
2. Choose a new master key and set it as `RAYONNE_MASTER_KEY`:

   ```bash
   openssl rand -hex 32
   ```
3. Run the command, and give it the private key on standard input:

   ```bash
   rayonne recover-files
   ```

   It protects each file with the new master key, after comparing it with the SHA-256 recorded in the database when there is one.
4. Set the new `RAYONNE_MASTER_KEY` on the server and start it.
5. Enter the secret settings again (API keys, mail password). They are encrypted with the lost master key only; the command lists them.
6. Help those who use an authenticator app, whose accounts the command lists: their secrets were also encrypted with the lost master key only. They sign in with a [recovery code](account-security.md#two-factor-authentication), then turn the second factor off and on again. Those who have no recovery code left need the SQL command given there.
7. Create a new recovery key, since the private key has been used, and set it up as described above. `upgrade-files` replaces the envelope of every file.

### Change the master key

1. Stop the server and back up the database and the objects.
2. Keep the current `RAYONNE_MASTER_KEY`, set `RAYONNE_NEW_MASTER_KEY` to the new key, and run:

   ```bash
   rayonne rotate-master-key
   ```
3. When it reports no error, set `RAYONNE_MASTER_KEY` to the new key, remove `RAYONNE_NEW_MASTER_KEY`, and start the server.

The contents are not encrypted again, only the object keys are wrapped again. Someone who has both the old master key and an old copy of the objects can still read that copy.

### Move the files to S3

Files are stored on the local disk (`RAYONNE_STORAGE_DIR`), or in an S3-compatible bucket as soon as `RAYONNE_S3_BUCKET` is set. `.env.example` lists the settings. The bucket only receives encrypted files, under neutral names.

Names and encryption are the same in both places. To move existing files:

1. Stop the server.
2. Copy the content of `RAYONNE_STORAGE_DIR` to the root of the bucket and keep the names, for example with `aws s3 sync ./data/objects s3://<bucket>/`.
3. Set the `RAYONNE_S3_*` variables, keep the same `RAYONNE_MASTER_KEY`, and start the server.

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

### Version 1

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | Version: `1` |
| 1 | 12 | Nonce of the next field, random |
| 13 | 48 | Object key, wrapped with the master key |
| 61 | 12 | Nonce of the content, random |
| 73 | | Content, encrypted in one piece |

There is no associated data, so swapped objects are not detected. This version is still written for the secret settings, and for files when no recovery key is set up.

It can only be decrypted whole, so opening a PDF downloads all of it first. For large PDFs, set up a recovery key and run `upgrade-files`.

### Secrets of authenticator apps

They are in `totp_secret` and `totp_pending_secret` of the table `users`, as `v1:` followed by the Base64 of a random 12-byte nonce, the ciphertext and the tag. The plaintext is the secret in Base32. Key: the master key. Associated data: `rayonne totp secret v1 ` with its final space, then the 16 bytes of the identifier of the account, so a secret copied to another account does not open.

When it starts, the server encrypts the secrets stored before this format, all of them or none.

### Test files

`backend/testdata/object-v1.bin` and `object-v2.bin` were made from this description by a separate Python program using OpenSSL. They contain `The Count of Monte Cristo`. The name is `0123456789abcdef`, the master key 32 bytes `07`, and the recovery private key 32 bytes `09`. `totp-secret-v1.txt` was made the same way, for the account whose identifier is 16 bytes `01`.

## Limits

- **The format has not been reviewed by a cryptographer.** Have it reviewed before converting files you cannot replace.
- X25519 and AES-GCM come from RustCrypto and Dalek libraries that have been audited in earlier versions. The `x-wing` and `ml-kem` crates have not been audited. Both are standard algorithms: another implementation can replace them without changing the stored files.
- Anyone with the public key can create an object that the recovery key opens. This is why `recover-files` checks the SHA-256 from the database. Covers have none recorded.
- Damage late in a large file is found while it is being sent. The download then breaks off instead of ending normally.
- Files are decrypted as they are sent, but uploads, the commands above and the comic reader still hold a whole file in memory.
- Names, sizes and dates of objects are not hidden, nor is anything in the database other than the secret settings and the secrets of authenticator apps. This includes the [text extracted for the search](search.md#decisions).
