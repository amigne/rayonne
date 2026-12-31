# Account security

How accounts and access work. The guides explain how to use them:
[your account](users/en/account.md), [accounts and registration](users/en/admin-accounts.md)
and [reading with an application](users/en/reading-apps.md).

## Deactivated and deleted accounts

A deactivated account loses its sessions, and its API tokens are refused, but everything
is kept for when it is activated again. Deleting an account also deletes the libraries
that nobody else administers. If the list of these changes before the confirmation,
nothing is deleted, and the new list is shown.

There is always at least one active global administrator. The files of deleted
libraries are removed at once; if storage does not answer, the server tries again
every 10 minutes.

## Passwords and sessions

A session lasts 30 days, and is removed from the database when it is over. Changing a password
asks for the current one, and ends the other sessions of the account. They can also be ended
alone. An account can give its password 20 times in a minute, right or not.

For someone who forgot their password, a global administrator, or the command
`rayonne password-link EMAIL` on the server, makes a link. It works once, for 24 hours, and a new
one replaces it. It stops working if its author is no longer an active global administrator, if
the account is deactivated, or if its email address changes. Only its hash is stored. Its use ends all the sessions of the
account; the second factor stays on, and is still asked for.

API tokens and connected assistants do not depend on the password. They are revoked one by one.

## Two-factor authentication

Once it is on, signing in asks for a code from an authenticator app (TOTP: six
digits, 30 seconds) after the password. Turning it on, turning it off and
replacing the recovery codes ask for the password again.

- A code is accepted once, also within its 30 seconds. The code before and the
  one after the current one are accepted, since clocks differ. If codes are always
  refused, check the time of the server.
- Turning it on gives ten recovery codes. Each replaces the app once. Only their
  hashes are stored, so they cannot be shown again, but they can be replaced.
- Five wrong attempts block the account, or the confirmation, for 15 minutes.
  Whoever knows the address of an account can cause it: on a public server, also limit
  the requests from each IP address in the reverse proxy.

The secret shared with the app is encrypted in the database with the master key of
the server: see [encryption.md](encryption.md).

Those who lost both their device and their recovery codes
[need an administrator](users/en/admin-troubleshooting.md#turning-off-someones-two-factor-authentication)
who has access to the database.

## API tokens

A token lets a program act for its owner, within limits chosen when it is created. It is
shown once, and works until it ends or is revoked, which takes effect immediately.

**What it can do.** Nothing that is not in this list:

| Right | Allows |
| --- | --- |
| `catalogue` | records, covers, search, what has changed, and the OPDS catalogue |
| `download` | downloading files |
| `read_online` | the files as the reader of the interface gets them |
| `add` | adding documents and files, without replacing any |
| `edit` | changing records and covers, and replacing files; with `add`, moving a document to another library |
| `trash` | seeing the trash, moving documents there and restoring them |
| `delete` | deleting documents for good, once in the trash, and single files |
| `personal` | the reading positions, statuses, annotations and ratings of the owner |

Without `personal`, records have neither the status nor the ratings of the owner, and
cannot be filtered or sorted by them. A program with `read_online` receives whole files,
even those that its owner may read but not download: the interface says so.

**Where.** In all the libraries of the owner, later ones too, or only in some. The others
do not exist for the program: lists, search, OPDS and counts leave them out.

**Until when.** After some days, after a date, or never. The list of tokens and a message
at sign-in tell which ones end within a week.

A token never has more rights than its owner has at the time of each request. If the owner
loses a library, a role or the right to download, so does the program.

The rights of a token can be reduced, never extended: create another one instead. The API
answers `403` with the code `token_right_missing`, and the name of the right in
`params.right`, when a program tries something else.

Some actions are not offered for any token: managing libraries (import, export, cleaning,
scans, completion, requests for many documents), sharing them, the account, tokens
themselves, the second factor, and the administration of the server.

### Assistants connected by signing in

An AI assistant can be [connected without a token to copy](mcp.md#signing-in). Its owner chooses
the same limits, and finds it in the same list, where it is reduced or disconnected at once. What
the assistant has only works for assistants, at `/api/mcp`: the rest of the API refuses it.

The server keeps a hash of each secret, never the secret:

| Secret | Lasts | |
| --- | --- | --- |
| Code | 1 minute | Works once, with a proof (PKCE) that only the assistant that asked has |
| Access token | 1 hour | Sent with each request |
| Refresh token | 90 days | Works once, and gives the next two tokens |

A code or a refresh token that is used twice was stolen, or its answer was lost. A refresh token
works again for one minute, if nobody has used the one that it gave. Otherwise, the connection
ends, with an entry in the [audit log](audit.md).

### Tokens made before rights could be chosen

They keep working with **full access**: everything that their owner can do, except tokens,
the second factor, sharing, accounts and settings. The preferences show it, and advise to
replace them. They can also be reduced there.

### Use

Programs send it in a header. [api.md](api.md) is their guide, and [mcp.md](mcp.md)
that of AI assistants:

```bash
curl -H "Authorization: Bearer $TOKEN" https://books.example.org/api/v1/libraries
```

## Reading applications (OPDS)

The catalogue is at `/api/opds`. Applications ask for a user name, which can be
anything, and a password, which is an API token. The password of the account does
not work there, so two-factor authentication is not bypassed.

Applications need a token with the rights `catalogue` and `download`: **Reading
application** in the preferences. They see the libraries that the token reaches, and only
offer the books that its owner may download. Use HTTPS: they send the token with each request.

An entry gives the first 5,000 characters of the summary, and 20 authors and 20 contributors at most.
