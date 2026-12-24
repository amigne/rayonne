# Calibre import and export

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
