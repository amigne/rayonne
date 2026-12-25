# Calibre import and export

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

## What is kept

A library imported from Calibre comes back the same: titles, authors, series,
publishers, tags, languages, identifiers, comments, dates, Calibre's own ratings,
sort texts, links, custom columns, covers, files, and the numbers and UUIDs of the
books. A test imports, exports and compares, twice.

Folder and file names are cleaned and shortened if needed. Calibre renames them
itself when a book is edited.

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
