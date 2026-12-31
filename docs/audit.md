# Audit log

Rayonne records who did what, and when, so that administrators can look into a
mistake or an intrusion.

## Who can read it

- Global administrators read the whole log, in the **Audit log** tab of the
  administration page (`GET /api/admin/audit`).
- The administrators of a library read the entries of that library, with the
  “Audit log” button (`GET /api/libraries/{id}/audit`).

## What is recorded

Each entry has a date, the account that acted, the action, what it was about,
and the outcome: `success`, `refused` (not allowed, or wrong credentials) or
`failed`.

| Family | Actions |
| --- | --- |
| `session` | sign-in, password accepted with a second factor still to give, sign-out, end of the other sessions |
| `account` | creation, change, deactivation, deletion, invitation, invitation cancelled, invitation accepted, second factor turned on or off, new recovery codes, password changed, link to choose a password made or used, new name, export of personal data |
| `settings` | registration, AI, access of assistants, sources of metadata, source modules added, changed or removed, recommendation of absent books and bookshops, email |
| `token` | creation, reduction and revocation of API tokens |
| `assistant` | connection of an AI assistant by signing in, refusal, reduction and disconnection, and the end of a connection whose secret was used twice |
| `library` | creation, import started, stopped, continued with a new access or ended, export, merged names, cleaning of files started or stopped, reading of scans turned on or off, started or stopped, automatic completion turned on or off, started, stopped or undone |
| `batch` | request for metadata about many books: start, stop, new try, discarded proposals |
| `member` | access given, changed or removed |
| `book` | upload, file added, replaced or removed, change of type, download with a link that an assistant got, edit (including accepted proposals), completion by the server itself, without an account, or undone, confirmation of what was to check, cover, also when the previous one is brought back, trash, restoration, permanent deletion, move to or from another library, which is not named |

Names are kept as they were at the time, so an entry can still be read once the
book or the account is gone. What a program did has the name of its API token.

## What is not recorded

- Passwords, tokens and the values of settings. An entry says which settings or
  fields were sent, not what was put in them. The email address of a failed
  sign-in is only kept if the account exists, because people sometimes type their
  password in the wrong field.
- What people read, download themselves, annotate or rate, including whether they share it.
  This is personal, and not the business of administrators.
- Sign-in attempts blocked because there were too many, and other requests from
  people who are not signed in. Anyone could otherwise fill the log. The failures
  that led to the block are recorded, at most 60 an hour in total for addresses without
  an account.
- What was refused or failed beyond 600 entries an hour for one person. The log of the server
  says so. What succeeds is always recorded.
- Details of more than 4 KiB, for what was refused or failed.
- Commands run on the server, such as `rayonne rotate-master-key`, except
  `rayonne password-link`.

## Retention

Entries are removed after 365 days, or the number of days in
`RAYONNE_AUDIT_RETENTION_DAYS`. The server checks every hour. This is not in the
interface, so that an administrator cannot use it to erase their own traces.

## Limits

The database refuses to change entries, and to delete them other than for the
retention period. This protects against mistakes in the application, not against
someone who controls the database.

An entry is written right after its action. If the database fails in between, the
action stands, and the missing entry is reported in the log of the server.
