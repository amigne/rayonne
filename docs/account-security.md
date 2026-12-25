# Account security

Users manage their own account in their preferences.

## Inviting someone

Nobody can create an account alone, unless the administrator opens registration. To
invite someone, a global administrator gives their address and their rights in the
administration page. The link that Rayonne sends works once, for seven days. Inviting
the same address again replaces the former link and its rights.

## Managing accounts

Global administrators change the name, the address and the rights of an account in
the administration page. They can also:

- **deactivate** it: nobody can sign in with it, its sessions are closed and its API
  tokens are refused, but nothing is deleted. Once it is activated again, it finds
  its libraries, its data and its tokens as they were;
- **delete** it, with its notes, its reviews and its other personal data. The
  libraries that nobody else administers are deleted too, with their books. A screen
  lists these libraries and the people who lose access to them. If the list changes
  before the confirmation, nothing is deleted, and the new list is shown.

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

Those who lost both their device and their recovery codes need someone who has
access to the database:

```sql
UPDATE users SET totp_secret = NULL, totp_last_step = NULL WHERE email = 'ada@example.org';
```

## API tokens

A token gives a program the same access as its owner. It is shown once, when it is
created, and works until it is revoked, which takes effect immediately.

A token cannot create, list or revoke tokens, nor change the second factor: the API
answers `403`. Someone who steals a token therefore loses it for good when it is
revoked.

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
