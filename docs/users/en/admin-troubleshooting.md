# Solving a problem

Start with the state of the services and their messages:

```bash
docker compose ps -a
docker compose logs --tail 100 app worker
```

`http://localhost:8080/api/health` tells whether the server and its database answer.

| Problem | What to do |
|---|---|
| Rayonne does not start, and asks for `RAYONNE_MASTER_KEY` | Add the key to `.env`. Use **the same one** if books are already stored |
| Rayonne does not start, and says that `RAYONNE_MASTER_KEY` is not the key of this database | Nothing was changed. Put back the key that was used until now; after a restoration, that of the backup. Find it, or use the [recovery key](../../encryption.md#recover-files-after-losing-the-master-key) |
| Someone who is invited receives nothing | Check **Email server** and the messages of `app`. Meanwhile, pass on the link that is shown |
| The codes of the second factor are always refused | Set the time of the server and that of the phone |
| Someone forgot their password | Give them a [password link](admin-accounts.md#managing-accounts) |
| The only administrator forgot theirs | See [below](#getting-back-in-without-a-password) |
| Someone lost both their phone and their recovery codes | See [below](#turning-off-someones-two-factor-authentication) |
| A large file is refused | Check the limit of your proxy. That of Rayonne is 200 MB, and can be [changed](../../uploads.md#large-files). Imports from Calibre have none |
| A PDF does not open, and a message tells of an update | Choose **Reload the page**: it was opened before the update of the server |
| “The PDF reader could not be loaded” | An extension of the browser may block the reader: allow your server, then choose **Try again**. The console of the browser gives the reason |
| “The server answered 502, without a reason” | The answer probably comes from your proxy: look at its messages, and at the state of `app` |
| The search does not find a new book | Wait for the end of the indexing, shown in **Manage**, then **Indexing** |
| A PDF has no text | It probably holds pictures of pages: see **Scanned documents**, in **Manage** |

## Getting back in without a password

When no other administrator can help, the server gives the link itself. Replace the address,
then run:

```bash
docker compose exec app rayonne password-link ada@example.org
```

Open the link within 24 hours, and choose a password. It works once.

## Turning off someone's two-factor authentication

First make sure that the request comes from this person. Replace the address, then run:

```bash
docker compose exec db psql -U rayonne -c \
  "UPDATE users SET totp_secret = NULL, totp_last_step = NULL WHERE email = 'ada@example.org'"
```

The answer `UPDATE 1` confirms the change. The person then signs in with their password
alone, and can turn two-factor authentication on again.

## Reporting a defect

Open an [issue](https://github.com/amigne/rayonne/issues), without any password, key or
address. For a security flaw, use the
[private form](https://github.com/amigne/rayonne/security/advisories/new) instead.
