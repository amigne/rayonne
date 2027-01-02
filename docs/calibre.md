# Calibre import and export

## Versions of Calibre

Libraries of Calibre 9 and of earlier versions can be imported. Calibre changes the
database of a library when a newer version opens it.

An export has the format of Calibre 8, which Calibre 9 updates when it opens the library.

When a `metadata.db` cannot be read, the log of the server tells why, after
`a Calibre library cannot be read`. It does not tell the folder nor the address.

## Import from Nextcloud

The user gives the address of their Nextcloud, and agrees on its own page, with
[Login Flow v2](https://docs.nextcloud.com/server/latest/developer_manual/client_apis/LoginFlow/index.html).
Their password never goes through Rayonne. Nextcloud then gives Rayonne an app
password, named _Rayonne_ in its security settings, which opens its WebDAV server. The
import goes on as described below, with the same settings and limits.

- During the analysis, the app password stays in the memory of the server. When the user
  gives up or closes the dialog, and after 15 minutes without use, Rayonne asks Nextcloud
  to delete it.
- An import keeps it in the database, as described [below](#the-access-to-the-source),
  and has it deleted at its end, also when it is stopped or fails.
- If Nextcloud does not confirm this, Rayonne asks again for two days, then tells the user
  to delete it. If the server stops during an analysis, nobody is told: delete _Rayonne_ in
  _Personal settings, Security, Devices & sessions_.
- Until then, it gives the same access to files as the account: Nextcloud has no
  narrower right for this.
- The address must be the one that Nextcloud gives for itself (`overwrite.cli.url` and
  the settings of its reverse proxy), with HTTPS.

## Import over WebDAV

The server connects over HTTPS, without going through a proxy, and only to addresses of the
Internet. When your WebDAV server is on the local network, allow its name or
address, as people write it:

```bash
RAYONNE_WEBDAV_LOCAL_HOSTS=nas.example.org,192.168.1.20
```

Any user can import into a library of their own, and so make the server connect to
these hosts, on any port.

## How an import goes on

An import runs in the server, in the background, whatever its source. It goes on when the
page is closed, when the user signs out and after a restart of the server. Its size and its
duration have no limit.

1. The server reads `metadata.db`, and keeps an encrypted copy of it in the storage until the
   end: what changes in Calibre during the import is not seen.
2. For each book, it gets the cover and the files one at a time, encrypts them and puts them
   in the storage. The book appears once they are all there.
3. It asks once more for the files that failed, then lists those that failed again. The
   administrators of the library can have these tried again later.

The temporary folder only holds `metadata.db` and one file at a time. The import waits when
less than 1 GiB would be left there, or in a local storage. Files have no size limit, and a large
one does not need more memory than a small one.

Each library has one import at a time, and so does each user. The server works on three at
once, and the others wait for their turn.

The import stops if the user who started it can no longer import into the library, or if their
account is deactivated.

### Limits of a catalogue

A `metadata.db` beyond one of these limits cannot be read, and the import fails:

| What | At most |
|---|---|
| Size of `metadata.db` | 1 GiB |
| Time to read it | 10 minutes |
| Texts read from it | 512 MiB |
| Memory to sort | 256 MiB |
| One value | 32 MiB |
| Tables, indexes and views | 20,000 |

What a book has beyond these is cut or left out, and the book is imported:

| What | At most |
|---|---|
| Title, and its form for sorting | 2,000 characters each |
| Authors, tags and identifiers | 500 of each |
| Their names, all together | 64 KiB |
| Its texts, all together | 1 MiB |
| Values in columns of one's own | 5,000 |
| Files | 50 |
| Name of a file | 1,000 bytes |

Only the first 500 columns of one's own are read. When two have the same label, or when the
library already has a column with this label for another kind of values, the new one gets a number:
`shelf_2`. Dates and numbers that do not exist are left out.

### When something fails

| What happens | What the import does |
|---|---|
| The source or the storage does not answer, or is full | It waits, longer after each failure and at most 15 minutes, then goes on. It never gives up |
| The source asks to wait (`429` or `503`, with `Retry-After`) | It waits for that time, at most one day at once. After three times in a row for one file, while the rest of the source answers, it goes on without this file, and asks for it again at the end |
| A transfer is cut | It goes on from there if the source allows it and the file has not changed. Otherwise it gets this file again from its start |
| A file is missing, or fails three times while the source still answers | It goes on with the others |
| The source refuses the access, twice in a row | It stops asking, which could lock the account, and waits for the user to give a new access |
| The source has no `metadata.db` at the beginning, or it cannot be read | It fails |
| The names in the catalogue cannot be saved | It fails |

### The access to the source

The user name and the password of a WebDAV server, or the app password of Nextcloud, are kept in
the database during the import, encrypted with the master key. They are never sent to the
browser or written to the logs. They are erased when the import is over or stopped, and when the
source refuses them. A backup of the database that was made during the import has them too,
encrypted.

After [a change of the master key](encryption.md), an import goes on with the same access. If the
master key was lost, the user has to give the access again.

### With the API

`POST /api/libraries/{id}/import` with `commit: true` starts an import and answers at once.
`GET /api/libraries/{id}/import` tells how far it is, then its result.

## Export

An admin of a library downloads it with the **Export** button: a ZIP archive with
the books, the covers and a `metadata.db`. Unpack it, then in Calibre choose
*Switch/create library* and the unpacked folder.

The archive is made while it is sent. It needs no room on the server, except for
`metadata.db`, and has no size limit. Its size is not known beforehand.

Files are decrypted piece by piece, except those in the first version of the format, which
are read whole into memory: see [encryption.md](encryption.md#version-1).

- A file that cannot be read is left out. The dialog lists these files, and so
  does `missing-files.txt` in the archive.
- If the download stops, the archive is incomplete: start again. It cannot be
  resumed. It also stops when nothing of it is read for five minutes, or less than 32 MB
  in ten minutes: do not pause it. Losing the right to export stops it too.
- At most six exports run at a time, and two for each person.
- The records of a library can have 512 MB together: descriptions, custom columns and articles count,
  not the files.
- Books in the trash are not exported.
- Scanned PDFs are the originals. If some have a [version with text](search.md#pdf-with-text),
  the dialog offers to export these instead, which the API calls `with_text=true`.

With the API, `POST /api/libraries/{id}/export` returns a link that works once,
for five minutes, without a session: treat it as a password. A reverse proxy must
not limit the duration of a response, nor store it before sending it.

## Languages

Documents only have languages that Calibre knows, stored as it stores them: by the codes of three
letters of ISO 639-3, such as `fra`. `backend/src/languages.tsv` lists them, without `und`, `mul`,
`mis` and `zxx`, which name no language.

- Other ways of writing them are converted: `fr`, `fre`, `fr-CA`, and names in English or in
  French, whatever their capitals and accents. Regional variants are not kept.
- When a file is added or a library imported, other values are left out. The report of an import
  and its result list them.
- The API refuses them, with the code `book_language_unknown`.
- Languages stored by an earlier version are converted when the server starts, and those that
  become the same are merged. Those that are not recognised stay: the edit dialog shows them as
  unknown, until someone changes the languages of the document. An export leaves them out, and
  its dialog lists them.

## What is kept

A library imported from Calibre comes back the same: titles, authors, series,
publishers, tags, languages, identifiers, comments, dates, Calibre's own ratings,
sort texts, links, custom columns, covers, files, and the numbers and UUIDs of the
books. A test imports, exports and compares, twice.

Folder and file names are cleaned and shortened if needed. Calibre renames them
itself when a book is edited.

## What Calibre has no field for

An exported library has one more custom column, _Document type_, for the
[type](browsing.md#types-of-documents) of each document: `book`, `comic`, `manga`,
`newspaper` or `magazine`. An import reads it back. You can change its values in Calibre.

- Its label is `rayonne_type`, or `rayonne_type_2` and so on if the library already has a
  column with this label. Rayonne neither uses nor changes that other column.
- Rayonne recognises its own column by `"rayonne": "type"` in the settings of the column
  (`display` in the table `custom_columns`), and does not show it among custom columns.
  Calibre removes this mark if you edit the column itself, its name for instance: it then
  becomes a column like the others.
- Without this column, or without one of these values, a document whose files are all CBZ or
  CBR is a comic, or a manga if [one of them says so](browsing.md#types-of-documents), and any other is a book.

### People of comics

Writers, artists and people without a known role are the authors of the book in Calibre. Each
role that someone has in the library also gets a custom column: _Writers_, _Artists_, _Inkers_,
_Colorists_, _Letterers_, _Cover artists_ and _Translators_, with labels such as
`rayonne_writer`, recognised in the same way (`"rayonne": "writer"`).

- An import reads them back, with the order of the people.
- To rename or remove a writer or an artist in Calibre, change both the authors and the
  column: someone who is still in the column is an author again after the import.

### Dates of books

Calibre only has whole days. A book of which only the month or the year of publication is known has
the first day there, and what is known, such as `1971` or `1971-03`, in the column _Issue date_. An
import reads it back, unless the date was changed in Calibre.

Calibre completes a year alone with January 1. An import therefore takes the January 1 of a book or a
comic for a year alone, unless _Issue date_ has this whole day. If it really is the day, give it again in
Rayonne: an export then says so in this column.

### Newspapers and magazines

An issue has the name of its publication as series, the title that Rayonne gives it as title, and
no author: Calibre then shows an unknown one, that an import leaves out. The number is also that in
the series if it is a whole number.

What Calibre has no place for is in custom columns, recognised in the same way, for the
publications that have it: _Frequency_ (`daily`, `weekly`, `monthly` or `other`), _Issue number_,
_Issue date_ and _Edition_. The date has the forms described in
[browsing.md](browsing.md#newspapers-and-magazines), and wins over that of Calibre, which always has
a day. An import leaves out a value that is not one of these.

The ISSN of the publication is the identifier `issn` of each issue. An import reads it back.

An import keeps the frequency that the publication already has in Rayonne, if any. A title made by
Rayonne goes on following the rest of the record, unless you changed it in Calibre.

The articles of an issue are in the column _Articles_, a long text. It is a list in JSON with one
article per line, in their order:

```json
[
{"authors":["Zoé Dupont"],"page":3,"section":"Politics","title":"Budget vote"},
{"title":"Cup final"}
]
```

Only `title` is needed. You can edit it in Calibre as long as it stays valid JSON; otherwise an
import leaves the articles of this issue out. Chapters are not exported: Rayonne reads them again
from the files.

## What is lost

What Rayonne does not import cannot be exported:

- Calibre's preferences, saved searches, virtual libraries and user categories;
- highlights made in Calibre's viewer, and notes about authors, series or tags;
- conversion settings, plugin data, news feeds and extra data files.

Calibre does not tell capitals from small letters: the tags `Novel` and `novel`
become one. The order of the tags of a book is not kept either: they are sorted.

Ratings, reviews and annotations made in Rayonne belong to their authors, and are
not exported either. Everyone can export their own from their preferences.

Libraries imported by an older version of Rayonne lack the ratings, the links and
the order of custom values. Importing again does not add them to existing books.
