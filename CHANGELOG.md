# Changelog

Changes that matter to those who use or run Rayonne. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- An icon for the tabs and bookmarks of browsers, and for the home screen of phones and tablets.
- *Administration → Accounts* lists the invitations that wait for an answer. A global
  administrator can cancel one: its link stops working at once.

### Changed

- `docker-compose.yml` names the images of the database and of the vector server with their
  digest: they only change with a new version of this file.
- The page of a book only shows the present size of each file, no longer the space saved when
  the server made it smaller.
- The OPDS catalogue gives large libraries in pages of 100 books, which reading applications
  follow by themselves.
- Clearing a rating asks before it deletes the review, and so does deleting a highlight that has
  a note, a view or a catalogue.
- When three imports are in progress, the others say that they wait for their turn.

### Fixed

- Files can be dropped to add books after a book with a cover was dragged. Before, the
  page had to be loaded again.
- The reader says that an EPUB or a comic is loading, and how much of an EPUB has come,
  instead of staying white. When the connection is lost, it says so and offers to try
  again.
- The cover of an EPUB is found when the book has one but does not name it, for example when
  its first page only shows an image. EPUBs that were there before and have no cover are
  looked at again, in the background.
- Edits are no longer lost: those of a record when another book finishes moving, those of an
  account when it is activated or deactivated, and corrections of proposals with Escape.
- *Back* on a password link that has expired no longer signs you out, and signing out without a
  network says that it failed.
- Errors are shown when a record is loaded again after a change, and long lists no longer keep
  empty places when books are added or removed.
- With the keyboard, the arrows turn the pages of an EPUB from its text, *Undo* can be reached
  while a dialog is open, and the closed side menu of small screens is skipped.
- Numbers, dates and punctuation follow the language of the interface everywhere.
- EPUBs whose package has a document type or entities get their text, authors and cover, and
  chapters protected by DRM are recognised whatever their name.
- A file whose date is 0101-01-01, which Calibre writes when it knows none, gets no date, and one
  without a title no longer gets a French one.
- English titles keep the capital of a letter, as in "Vitamin A".
- A PDF with text is made later when storage does not answer, and what was read again before a
  second reading was stopped goes to the search.
- Settings of the AI that are refused change nothing.
- When one book of a request about many books fails, the answers for the others are kept.
- Titles with a control character no longer break the OPDS catalogue, nor an import from Calibre.
- When the database stops answering while a book is added, its files are never deleted if the book
  was saved. On a local disk, a file that was just stored survives a power cut.
- A background job that fails unexpectedly starts again, without stopping the others.

## [0.0.0] - 2026-12-29

The first release.

### Added

- Libraries: create them, share them with roles, and add, edit, move to the trash
  and delete books. Files can be dropped on a library or among its
  books, or on a book to add a format or replace its file.
- Moving a book to another library, by dragging it there or with *Move to…*. Its record,
  files, annotations, ratings and reading positions go with it, and it can be undone.
- Types of documents: books, comics, newspapers and magazines, chosen when a file is
  added, that people can correct for one document or for several, filter by, and find
  again after an export to Calibre.
- People of comics with their roles, read from `ComicInfo.xml` or edited: writers,
  artists, inkers, colorists, letterers, cover artists and translators.
- Newspapers and magazines with a name, a frequency, a number, a date and an edition
  instead of authors. A date can be a day, a week, a month or a year. Issues are shown
  together in their order, by year and by month, and all this survives an export to
  Calibre.
- Contents of documents: chapters of EPUB and PDF files, and articles of newspapers and
  magazines, that editors list with their authors, section and page. Both open the reader
  at the right place, and the search finds articles.
- Import from and export to Calibre, from the browser, from Nextcloud without giving
  its password, over WebDAV or from a folder of the server. Libraries of Calibre 9 are
  read too. Imports of any size, with files of any size, go on in the background, with their
  progress on screen, and by themselves after a failure or a restart.
- Reading EPUB, PDF, CBZ and CBR in the browser, resuming where the reader stopped,
  with annotations.
- Languages of documents, one or several, chosen by their name among those that Calibre
  knows. Those that a file or a library writes in another way are converted.
- Browsing as a list, a grid, a carousel or shelves, with filters, saved views and
  combined catalogues. On shelves, a book comes off with its cover, loaded in
  advance, then goes back to its place the same way.
- Search in the records and inside the books, by words and by meaning, with
  embeddings computed locally.
- The text of scanned PDF and EPUB files is recognised by the server with Tesseract, in French,
  English, German, Spanish and Italian, so that they are searched and completed like the others.
  Files do not change, and nothing leaves the server. Libraries can turn it off. Pages that are bent,
  old or badly printed are read again by a second engine, PP-OCR, and the better text is kept.
- Scanned PDFs can be downloaded with their recognised text, to select and copy it. This is another
  file, which looks the same: the original stays, and exports have it unless one chooses otherwise.
- New books and comics are completed by themselves from public sources. What is not sure is marked
  "To check", with a filter and the values to choose from. The record tells where each value comes
  from, and all this can be undone or turned off. An AI, if there is one, chooses between the
  sources that disagree, without writing any fact, and libraries can do without it.
- Issues of newspapers and magazines are recognised among new PDF and EPUB files, attached to their
  publication, and get their number, date and edition from the file and its name. The ISSN of
  a publication is kept and shown. The catalogues of periodicals are only asked about new
  publications, once.
- Comics are also looked for in the Grand Comics Database, which gives the role of each person. Its
  limits are followed by themselves, and it is named with its licence next to what it gave.
- Every book and comic has a cover: that of the file if it is good enough, otherwise that of Open
  Library, otherwise one made from the title and the authors. The previous one can be brought back.
- Titles, people, publishers and series of new files and of sources are written in one way.
- The ISBN of a new book is found in its file, in the metadata or on the copyright page,
  when it is certain to be that of this edition.
- Metadata from Open Library, the national libraries of France, Germany and Spain, Google
  Books or an AI, on request, and saved once a person has reviewed them. Libraries also
  tell who did what in a comic.
- Ratings by criterion, reviews, and explained recommendations.
- Accounts by invitation or open registration, that administrators can edit,
  deactivate and delete. They have no rights on the libraries that nobody shared with
  them: those who used a version from before 0.0.0 lose this access.
- Changing one's password, and ending the other sessions. Someone who forgot theirs gets a
  link from an administrator, or from the command `rayonne password-link`.
- Two-factor authentication, an OPDS catalogue and an audit log.
- The server does not start with a wrong master key, so that no file is encrypted with it.
  Commands that change keys do not run at the same time as the server or the worker.
- When a page was opened before an update of the server, the PDF reader says so and offers to
  reload it, then comes back to the same document. When it cannot be loaded for another
  reason, it says that too.
- Files are downloaded under the name that they were added with, accents and other alphabets
  included.
- API for other programs, below `/api/v1`, that updates of the server do not break: they add
  documents with their record, find them by ISBN, identifier or file, change, move, download and
  delete them, and follow what changes. It has a guide with examples. Each token can make 600
  requests a minute, and pages of other websites are refused, unless the administrator chooses
  otherwise. The other routes are only for the interface.
- Dialogs ask before they close with changes that are not saved, or with a token or recovery codes
  that were not copied. What could not be loaded or saved is said, and can be tried again.
- AI assistants, such as Claude, can use the libraries through the Model Context Protocol, at
  `/api/mcp`, with an API token: they search, read passages and quote the page, and, only if
  the token allows it, add, change, move, download and move to the trash. What they read is sent
  to the company that runs them. The administrator can turn it off.
- Assistants such as Claude and ChatGPT are connected without copying a token: a page of
  Rayonne asks what they can do. This needs `RAYONNE_PUBLIC_URL`.
- API tokens whose rights, libraries and end are chosen. Those made with a version from before
  0.0.0 keep full access: the preferences tell which, to replace them.
- Settings of the server in the administration page. Keys and passwords are never
  shown again: asterisks tell that one is saved.
- EPUB and CBZ files take less space, without losing anything: useless files and copies
  are left out, and images are compressed better. Those that are already there are
  cleaned in the background after the update. Owners of a library can clean its files
  again, and read what was decided for each one.
- Encrypted storage of files, on the local disk or in an S3-compatible bucket, with
  an offline recovery key. Without this key, the administration page warns that losing the
  master key loses all the files.
- Interface in French and English, in the language of the browser or the one that was
  chosen, with a light and a dark theme.
- Docker images for amd64 and arm64.
- Licences and copyrights of all that the image contains, from the bottom of each page.

[Unreleased]: https://github.com/amigne/rayonne/compare/v0.0.0...dev-0.0.1
[0.0.0]: https://github.com/amigne/rayonne/releases/tag/v0.0.0
