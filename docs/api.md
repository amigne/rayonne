# API for programs

Programs can add, find, read, change, download and delete the documents of your libraries, below
`/api/v1`. A page of your server, `/api/docs`, describes each route: parameters, answers, errors
and rights. Your browser gets what displays it from `cdn.redoc.ly`. `/api/v1/openapi.json` is the same for tools, some of which make a library for your
language from it.

The interface has an API of its own, at the other addresses below `/api`. It is internal: it
changes with the interface, at any time and without notice.

- [Getting a token](#getting-a-token)
- [A first program](#a-first-program), in the shell
- [The same in Python](#the-same-in-python)
- [Keeping a copy up to date](#keeping-a-copy-up-to-date)
- [Rules](#rules): pages, versions, errors, limits
- [What can change](#what-can-change)

## Getting a token

In the **Preferences**, under **API tokens**, create a token with only the rights and the libraries
that the program needs. It is shown once. See
[what a token can do](account-security.md#api-tokens): never more than its owner.

| To | Right |
| --- | --- |
| list the libraries, find books, read records and covers, follow changes | `catalogue` |
| download files | `download` |
| add books and files | `add` |
| change records and covers, replace a file, move a book (with `add`) | `edit` |
| move to the trash, restore | `trash` |
| delete a book for good, or one of its files | `delete` |
| read and change the reading status | `personal` |

A token goes in the header `Authorization: Bearer`. Keep it out of your scripts, in the
environment for example:

```sh
export RAYONNE=https://books.example.org/api/v1
export TOKEN=rayonne_...
```

## A first program

These examples need `curl` and `jq`. The first one lists the libraries, and keeps the identifier of
the first one:

```bash
curl -sS --fail-with-body -H "Authorization: Bearer $TOKEN" "$RAYONNE/libraries" | jq .
LIBRARY=$(curl -sS -H "Authorization: Bearer $TOKEN" "$RAYONNE/libraries" | jq -r '.libraries[0].id')
```

Add a book. The part `record` is not required: what it says goes before what the file says. A part
`cover`, a JPEG image, can come with it.

```bash
curl -sS --fail-with-body -H "Authorization: Bearer $TOKEN" \
  -F 'record={
        "title": "Le Comte de Monte-Cristo",
        "authors": ["Alexandre Dumas"],
        "languages": ["fra"],
        "identifiers": [{"type": "isbn", "val": "978-2-07-040537-4"}]
      }' \
  -F file=@monte-cristo.epub \
  "$RAYONNE/libraries/$LIBRARY/books" | jq '{status, id: .book.id}'
```

`status` is `added`, or `duplicate` if the library had this file: nothing changes then, not even the
record. It is `restored` if the book that has this file was in the trash: it leaves it, as it was. That needs
the right `trash` too.
After a cut, just send it again. To know whether a file is there before sending it, ask for its
SHA-256.

Find it by its ISBN, however it is written, or by its file:

```bash
BOOK=$(curl -sS -H "Authorization: Bearer $TOKEN" "$RAYONNE/books?isbn=9782070405374" | jq -r '.books[0].id')
SUM=$(sha256sum monte-cristo.epub | cut -d ' ' -f 1)
curl -sS --fail-with-body -H "Authorization: Bearer $TOKEN" "$RAYONNE/books?sha256=$SUM" | jq .total
```

Change its record. Fields that are not sent stay as they are:

```bash
curl -sS --fail-with-body -X PATCH -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' -d '{"tags": ["Aventure", "Classique"]}' \
  "$RAYONNE/books/$BOOK" | jq .tags
```

Download its file, then move the book to the trash. With `-C -`, `curl` goes on with a file that was
cut:

```bash
curl -sS --fail -H "Authorization: Bearer $TOKEN" -o copy.epub "$RAYONNE/books/$BOOK/formats/EPUB"
curl -sS --fail -H "Authorization: Bearer $TOKEN" -C - -o part.epub "$RAYONNE/books/$BOOK/formats/EPUB"
curl -sS --fail-with-body -X POST -H "Authorization: Bearer $TOKEN" "$RAYONNE/books/$BOOK/trash"
```

`POST /books/{id}/restore` takes it back. `DELETE /books/{id}` deletes for good a book that is in the
trash: only administrators of the library can.

## The same in Python

With [Requests](https://requests.readthedocs.io):

```python
import json
import os
import time

import requests

API = os.environ["RAYONNE"]
session = requests.Session()
session.headers["Authorization"] = f"Bearer {os.environ['TOKEN']}"


def call(method, path, **options):
    """Sends a request, waits when there are too many, and stops on errors."""
    while True:
        answer = session.request(method, API + path, timeout=300, **options)
        if answer.status_code != 429:
            break
        time.sleep(int(answer.headers["Retry-After"]))
    if not answer.ok:
        error = answer.json()
        raise RuntimeError(f"{error['code']}: {error['error']}")
    return answer


library = call("GET", "/libraries").json()["libraries"][0]["id"]

record = {
    "title": "Le Comte de Monte-Cristo",
    "authors": ["Alexandre Dumas"],
    "identifiers": [{"type": "isbn", "val": "978-2-07-040537-4"}],
}
# Read first, so that it is whole again if `call` has to send it twice.
with open("monte-cristo.epub", "rb") as file:
    content = file.read()
added = call(
    "POST",
    f"/libraries/{library}/books",
    data={"record": json.dumps(record)},
    files={"file": ("monte-cristo.epub", content)},
).json()
print(added["status"], added["book"]["id"])

book = call("GET", "/books", params={"isbn": "9782070405374"}).json()["books"][0]
```

Two programs, or a program and a person, can change the same record. Send the version that you
read: if it is not the current one any more, nothing changes, and the answer is `412` with the code
`record_changed`. Read the record again, and decide.

```python
while True:
    answer = call("GET", f"/books/{book['id']}")
    tags = answer.json()["tags"] + ["Classique"]
    try:
        call(
            "PATCH",
            f"/books/{book['id']}",
            json={"tags": tags},
            headers={"If-Match": answer.headers["ETag"]},
        )
        break
    except RuntimeError as error:
        if not str(error).startswith("record_changed"):
            raise
```

Downloads can be large: write them as they come.

```python
for file in book["files"]:
    if file["can_download"]:
        path = f"/books/{book['id']}/formats/{file['format']}"
        with call("GET", path, stream=True) as answer:
            with open(f"copy.{file['format'].lower()}", "wb") as copy:
                for block in answer.iter_content(1 << 20):
                    copy.write(block)
```

Several books, 100 at most, can be changed or moved to the trash by one request. Each one has its
result:

```python
results = call("POST", "/books/trash", json={"books": [book["id"]]}).json()["results"]
for result in results:
    print(result["id"], result["error"]["code"] if result["error"] else "in the trash")
```

## Keeping a copy up to date

`GET /changes` gives the books that were added, changed or deleted, without reading the others
again. Without `since`, it gives them all. Keep `next`, which is where to go on from:

```python
def follow(copy, since=None):
    """Brings a copy of the records up to date. Returns where to go on from next time."""
    while True:
        params = {"since": since} if since else {}
        answer = call("GET", "/changes", params=params).json()
        for change in answer["changes"]:
            if change["deleted"]:
                copy.pop(change["id"], None)
            else:
                copy[change["id"]] = change["book"]
        since = answer["next"]
        if not answer["more"]:
            return since


copy = {}
since = follow(copy)
print(len(copy), "books")

# Later, as often as needed: only what changed comes.
call("POST", f"/books/{book['id']}/restore")
since = follow(copy, since)
print(copy[book["id"]]["title"])
```

- `deleted` means that the book is no longer in this library: it is in the trash, deleted for good, or
  in another library.
- Deletions are remembered for 90 days. If `since` is older, the answer is `410` with the code
  `changes_expired`: start again with an empty copy and without `since`. Do so too after a backup of
  the server was restored.
- A book may come although you see no difference in it. Its reading status and `pending` are not
  followed.
- When the owner of the token loses access to a library, its books are no longer told, not even as
  deleted: compare the libraries of `GET /libraries` with those of your copy.

## Rules

**Pages.** Lists have `limit` (50 by default, 200 at most) and `offset`, and answer with `total`. Sort
with `sort` and `order`. To read a whole library, use `/changes` instead, whose `limit` is 100 by
default and that has `since` in place of `offset`: books that move in the list while you read it are
not missed.

**Dates.** Moments are in UTC, such as `2026-12-27T10:00:00Z`. Days are `YYYY-MM-DD`.
`pubdate` is always a whole day: the first one, when only the month or the year is known.
`date_precision`, next to it, tells what is known. To write only this, send `"pubdate": "1971"` or
`"1971-03"`, and an empty text when nobody knows it. Sending back the day that you read changes nothing;
add `"date_precision": "day"` if it is really that day.

**Names.** A field that you send and that does not exist is refused, as is an unknown parameter: a
mistake is never ignored. An empty text or an empty list clears a field; `null` is as if the field
was not there.

**Processing.** A new book is ready at once, then the server cleans its file, completes its record and
reads its text. `pending` says what is left. Its record and the SHA-256 of its file can change
until it is empty. `original_sha256` keeps that of the file that you sent, and `sha256` finds both.

**Trying again.** After a cut, any request can be sent again: adding the same file, moving, trashing
or restoring twice changes nothing the second time. `404` on a second deletion means that the first
one was done. With `If-Match`, `412` can mean that your own change was made: read the record.

**Time.** A request has 60 seconds to send what it has. A file can take longer, as long as no 60
seconds pass without a part of it.

**Errors.** They have a status, and a body such as
`{"code": "book_not_found", "error": "no such book"}`, sometimes with `params`. Only count on `code`.

| Status | Meaning |
| --- | --- |
| `400` | the request is not right: `code` says why |
| `401` | no token, or one that is wrong, revoked or over |
| `403` | the token does not have this right (`token_right_missing`), or its owner cannot do this (`forbidden`, `download_forbidden`) |
| `404` | no such book, file or cover |
| `409` | the current state does not allow it, such as `format_exists` or `last_file` |
| `410` | `changes_expired`: read all the books again |
| `412` | `record_changed`: read the record again |
| `413`, `415` | the file or the request is too large, or the format of the file is not supported. A request on several books has 2 MB at most: send fewer of them. For a list, the records are too large together (`too_large`): lower `limit` |
| `429` | too many requests: wait for the seconds of `Retry-After`. All the programs of one person have four requests at the same time, and four more that send a file, without those that read files: others wait for 30 seconds, then get this. So does a long answer while the former ones are not read, and a file beyond the 16 that are on their way |

**Limits.** Each token can make 600 requests a minute, unless the administrator chose otherwise. The
size of the files that are sent [is limited too](uploads.md#large-files). An answer
is cut when nothing of it is read for five minutes. A long one is also cut when it takes more than an hour,
less for a smaller one, or sooner when the server lacks room on its disk: files are not concerned, but stop once their reader lost access. One
person can receive 16 files at the same time, and as many with all their programs. A record has 500 names of 500
characters in each list, 100 identifiers, a title of 2,000 characters and other texts of 500,000 at
most. All its names, tags and identifiers have 64 KiB at most together, its summary and the values of
its columns 1 MiB, and the whole record 4 MiB. A request without a file has 2 MB at most, and the
`record` of a new book 1 MiB.

**Web pages.** Browsers do not let the pages of other websites use the API, unless the administrator
allows the address of the website. See [the settings](#settings-of-the-server).

## What can change

These can come in version 1 without notice, so a program must ignore what it does not know:

- new routes, new parameters and new fields that are not required;
- new fields and new headers in answers;
- new values in answers where the description lists them, such as other steps in `pending`;
- new codes of errors, and other texts in `error`.

Anything else needs a version 2, at another address: removing or renaming a route, a field or a
parameter, giving another type or meaning, requiring more, or another right or status. Version 1
would then stay for at least a year, with a note in the [changelog](../CHANGELOG.md).

[A copy of the description](api-v1.json) is kept with the code. The tests of the server compare both,
and fail if a program that counts on version 1 would stop working.

## Settings of the server

| Variable | Effect |
| --- | --- |
| `RAYONNE_API_RATE` | Requests of each token in a minute: 600 by default, 0 for no limit. Reading applications count too, but not the interface |
| `RAYONNE_API_ORIGINS` | Addresses of websites whose pages can use `/api/v1` from a browser, separated by commas, such as `https://tool.example.org`. None by default |
