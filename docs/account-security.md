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
every hour.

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

The secret shared with the app is encrypted in the database with the master key of
the server: see [encryption.md](encryption.md).

Those who lost both their device and their recovery codes
[need an administrator](users/en/admin-troubleshooting.md#turning-off-someones-two-factor-authentication)
who has access to the database.

## API tokens

A token gives a program the same access as its owner. It is shown once, when it is
created, and works until it is revoked, which takes effect immediately.

Some actions need someone who signed in, and the API answers `403` to a token:

- creating, listing or revoking tokens, and changing the second factor;
- creating accounts and invitations, and changing the settings of the server;
- sharing a library, or removing someone from it.

Someone who steals a token therefore loses access for good when it is revoked.

Programs send it in a header:

```bash
curl -H "Authorization: Bearer rayonne_..." https://books.example.org/api/libraries
```

## Reading applications (OPDS)

The catalogue is at `/api/opds`. Applications ask for a user name, which can be
anything, and a password, which is an API token. The password of the account does
not work there, so two-factor authentication is not bypassed.

Applications see the libraries of the owner of the token, and only offer the books
that the owner may download. Use HTTPS: they send the token with each request.
