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

- The app password stays in the memory of the server. It is not sent to the browser,
  stored in the database or written to the logs.
- It serves for the analysis and the import, then Rayonne asks Nextcloud to delete it.
  This also happens after an import that fails, when the user gives up or closes the
  dialog, and after 15 minutes without use.
- If Nextcloud does not confirm this, the user is told to delete it. If the server of
  Rayonne stops in between, nobody is told: delete _Rayonne_ in _Personal settings,
  Security, Devices & sessions_.
- Until then, it gives the same access to files as the account: Nextcloud has no
  narrower right for this.
- The address must be the one that Nextcloud gives for itself (`overwrite.cli.url` and
  the settings of its reverse proxy), with HTTPS.

## Import over WebDAV

The server downloads the library to its temporary folder, then imports it. It
connects over HTTPS, without going through a proxy, and only to addresses of the
Internet. When your WebDAV server is on the local network, allow its name or
address, as people write it:

```bash
RAYONNE_WEBDAV_LOCAL_HOSTS=nas.example.org,192.168.1.20
```

Any user can import into a library of their own, and so make the server connect to
these hosts, on any port.

- An import downloads at most 20 GiB. `RAYONNE_WEBDAV_MAX_BYTES` changes this limit,
  in bytes: the temporary folder needs this much room.
- Books larger than an upload can be (`RAYONNE_MAX_UPLOAD_BYTES`) are left out.
- An import takes at most six hours, and each user has one at a time.

## Export

An admin of a library downloads it with the **Export** button: a ZIP archive with
the books, the covers and a `metadata.db`. Unpack it, then in Calibre choose
*Switch/create library* and the unpacked folder.

The archive is made while it is sent. It needs no room on the server, except for
`metadata.db`, and has no size limit. Its size is not known beforehand.

Files are decrypted piece by piece, except those stored before a recovery key was
set up, which are read whole into memory: see [encryption.md](encryption.md).

- A file that cannot be read is left out. The dialog lists these files, and so
  does `missing-files.txt` in the archive.
- If the download stops, the archive is incomplete: start again. It cannot be
  resumed.
- At most three exports run at a time.
- Books in the trash are not exported.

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
[type](browsing.md#types-of-documents) of each document: `book`, `comic`, `newspaper` or
`magazine`. An import reads it back. You can change its values in Calibre.

- Its label is `rayonne_type`, or `rayonne_type_2` and so on if the library already has a
  column with this label. Rayonne neither uses nor changes that other column.
- Rayonne recognises its own column by `"rayonne": "type"` in the settings of the column
  (`display` in the table `custom_columns`), and does not show it among custom columns.
  Calibre removes this mark if you edit the column itself, its name for instance: it then
  becomes a column like the others.
- Without this column, or without one of these values, a document whose files are all CBZ or
  CBR is a comic, and any other is a book.

### People of comics

Writers, artists and people without a known role are the authors of the book in Calibre. Each
role that someone has in the library also gets a custom column: _Writers_, _Artists_, _Inkers_,
_Colorists_, _Letterers_, _Cover artists_ and _Translators_, with labels such as
`rayonne_writer`, recognised in the same way (`"rayonne": "writer"`).

- An import reads them back, with the order of the people.
- To rename or remove a writer or an artist in Calibre, change both the authors and the
  column: someone who is still in the column is an author again after the import.

### Newspapers and magazines

An issue has the name of its publication as series, the title that Rayonne gives it as title, and
no author: Calibre then shows an unknown one, that an import leaves out. The number is also that in
the series if it is a whole number.

What Calibre has no place for is in custom columns, recognised in the same way, for the
publications that have it: _Frequency_ (`daily`, `weekly`, `monthly` or `other`), _Issue number_,
_Issue date_ and _Edition_. The date has the forms described in
[browsing.md](browsing.md#newspapers-and-magazines), and wins over that of Calibre, which always has
a day. An import leaves out a value that is not one of these.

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
