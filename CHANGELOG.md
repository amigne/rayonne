# Changelog

Changes that matter to those who use or run Rayonne. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

The database is updated when the server starts: make a backup first. Downloading
`docker-compose.yml` again is recommended: it gives the database more shared memory.

### Added

- The line of each file that is added fills as it is sent, with the percentage, then says that the server
  processes it. The button that adds a format to a book does the same.
- Manga are a type of their own, and open from right to left. A CBZ or a CBR that says it is one is added as
  a manga, and comics that are already there can be changed all at once, with nothing else lost.

### Changed

- The page of a document shows its files before its contents.
- *Reading direction* takes the place of the button *Manga*, and is also there for the PDF and EPUB files of
  comics and manga. The direction chosen before for a comic is kept.

### Fixed

- Moving or changing many books goes on when the database is absent for a moment, and its end is always
  told. A change of many books that takes more than an hour is given up, and changes nothing.
- Deleting a book or one of its files no longer fails when something else changes it at the same moment.
- Files are no longer left in the storage, or temporary files on the disk, when the server stops suddenly
  or when a file is replaced while it is being cleaned.
- A book or a comic that comes from Calibre with the date of a January 1 has its year alone, whenever the
  library is imported, and those that 0.1.0 imported get it too. An export from Rayonne tells when it is
  really that day, and an import reads it back.
- EPUB files whose description is in an old encoding can be added, and the day of their publication is
  no longer the one before when they were made east of Greenwich.
- The cleaning keeps the files that only the document type of a page names, those whose address is written
  with entities in a style, and the bookmarks of Calibre. An archive inside a comic no longer prevents its
  cleaning.
- A book restored while it is being cleaned gives those that are inside it too. A simulation tries again
  a file that the storage cannot give for a moment.
- The version for reading of a Kindle file, and the PDF with the text of a scan, stay when they cannot be
  made again. A file replaced while it is being read no longer gets the text of the former one.
- The completion marks as doubtful two different days of the same year. What Open Library says of another
  edition, and a book of a source module whose authors are others, are left out.
- When a source fails for good, those of other countries are asked. An issue found by its ISSN no longer
  waits for a catalogue that does not answer, nor does a completion that starts again for a former limit.
- The AI is asked again when the series of a book changes, and only then when its answer cannot be used.
- Undoing the completion of an issue also takes back the ISSN and the frequency that it gave to its
  publication, unless other issues rely on them.
- A volume 2.5 is no longer read as 2, nor "Marabout 2003" as March. The types of the identifiers of a
  Calibre library are recognised in capitals too.
- The images offered as cover no longer overlap their names and their buttons, and are shown whole.
- Windows about libraries and books: the focus no longer gets lost after a confirmation or from one review
  to the next, and a book that someone else deleted or restored no longer stops the review nor stays in
  the trash, whose next books are no longer skipped.
- The former cover no longer stays on screen after a completion is undone or a review is saved, and an
  open record shows what a change of many books did to it. Choosing the present cover cancels an image
  that is still coming.
- Numbering several books no longer leaves out those that stopped matching the filters. *Delete* no longer
  acts on the chosen books behind an open record. *Confirm and next* only leads to books that can be
  corrected, and a new search of proposals asks before it forgets what was chosen.
- The failures of an upload are shown even if its message was closed. An import from Nextcloud whose access
  is over asks to sign in again. An export says when its download did not start, and when it was stopped
  because it was too slow.
- Reader of comics: passed pages no longer go on loading, the left page of two is shown without waiting
  for the right one, a bookmark is put on the right page even before it is there, and a last page that
  cannot be read no longer marks the comic as read. The direction of reading is no longer lost when the
  settings could not be read.
- Reader of EPUBs: the arrows follow books written from right to left, **Back to where I was** saves the
  place at once, and the text has a name for screen readers.
- A document can be asked for again when the server asks to wait, or when the reading of a PDF is
  interrupted. Passages that could not be highlighted are sent once more when the document is closed, and
  sharing a note no longer replaces what was written on another device.
- A missing S3 bucket is no longer taken for files that are already deleted.
- The audit log no longer says that books went to the trash when they were already there.
- With the supplied `docker-compose.yml`, large searches and the restoration of a large database no longer
  lack shared memory.

## [0.1.0] - 2027-01-01

The database is updated when the server starts: make a backup first, which is needed to go back to
0.0.2. Downloading `docker-compose.yml` again is optional.

### Added

- The button that reads a book chooses the format, when the browser can read several of them. It
  starts with the one that you read last.
- Several books can be chosen in the grid and in the list as in a file manager: with a rectangle, with
  Ctrl or Shift and a click, or with the keyboard alone. All of them can go to the trash or to
  another library at once, 5,000 at most, and *Undo* brings them back. Those that cannot be moved are
  named.
- The metadata of several books can be changed together: a value for all, names to add or to remove,
  numbers in a series. A summary comes first, all the books change or none, and *Undo* gives them
  their former values back.
- AZW3, AZW, MOBI and PRC files, for Kindle, can be added, read in the browser and searched like the others. So
  can those that libraries already had from Calibre. The file that was added is the one that people
  download. A protected one is kept, but cannot be read here.
- Other catalogues can be asked about books, with source modules: small programs, in any language, that
  follow a [published contract](docs/source-modules.md). The global administrator adds them under
  *Metadata sources*, tries them first, and chooses whether they also complete new books. An example and
  a command that checks a module come with it.
- The AI can write a summary and tags for the books that no source knows, if it says that it knows
  them. An administrator of the library turns this on in *Automatic completion*. What it wrote is
  marked, and to check.
- The cover of a document can be chosen in *Edit metadata* among the images of its files, those of the
  sources, an image of the device, or one at an address of the web. An image can be dropped there too.
- A book hidden in the EPUB file of another one is taken out, and added to the library with the tag
  `SYSTEM:Embedded`. The cleaning of files used to delete it when nothing in the book named it. For the
  books that are already there, start *Clean the files*: only those that were left as damaged are looked
  at again by themselves.
- The cleaning of EPUB files also removes those that a book lists but never uses. *Simulate* says what a
  cleaning would do, and changes nothing.
- The publication date of a book or a comic can be a day, a month, a year alone, or unknown. Files and
  sources that only give a year no longer make it January 1, and a date set to *Unknown* is not looked
  for again. The update shows the dates of January 1 that nobody entered or confirmed here as a year
  alone, since they nearly always come from one. A book really published on that day only shows its year
  too: give the day again in *Edit metadata*, for one book or for several. In the API, `date_precision`
  tells what is known of `pubdate`, which stays a whole day.
- A library can be hidden from the account of someone, until they give their password again. It hides
  again after a delay, or at once with F8 or *Hide now*. API tokens, assistants and reading
  applications do not reach it.
- The page of a book has links to look for it on Amazon, on Kobo and on the other sites that the
  global administrator chose, first on those in its language. They lead to its own page when Calibre
  gave its Amazon identifier, or else search for its ISBN, or its title. The sites are now under
  *Bookshops* in the administration, where those of Amazon are added without typing an address.
  Those that you had chosen stay as they were.

### Changed

- Comics open at once, whatever their size: only the pages that are read are taken from the storage,
  and a large comic no longer holds up those who open another one. The list of the pages of a CBR is
  kept, encrypted, so that opening it again is as fast.
- An EPUB opens once its first pages came, whatever its size: its images, fonts and styles are
  loaded when they are needed, and the next chapter in advance. After a cut of the connection,
  a button asks again for what did not come.
- The pages of a comic can have 192 MiB each once unpacked, instead of 64. When a page cannot be shown,
  a button goes on to the next one.
- The actions for the documents chosen are in a menu, in a bar that stays at the bottom.
- Programs that send two identifiers of the same type for a book are refused, as in the dialog.
- EPUBs that were left as damaged, such as those with a document type, are looked at again by
  themselves, once.

### Fixed

- When an EPUB lists an image, a font or a style that it does not hold, the next ones are right.
- A page of a comic that is not an image says so, instead of *Something went wrong*.
- When the system stops a tool that reads a PDF, for want of memory, the file is read again later:
  a cut text, list of chapters, ISBN or cover is no longer kept. Waiting for its turn no longer
  counts as a failed try.
- *Try failed files again* also looks for the ISBN, the length and the scanned pages of these files.
- Correcting the title or the authors of a book that waits for its completion forgets what was said of
  the former ones, as correcting its ISBN did: it no longer gets the summary of another book.
- When memory is short, the system stops the reading of scans before the server.
- After the embeddings server was off behind a proxy, books that were put aside come back at once.
- A failure that comes once a dialog is closed is told in most dialogs, and a late answer no
  longer closes another one. The window of the members of a library stays until a change ends.
- A note that could not be saved is sent again when the book is closed, and given back if it still
  cannot be. Deleting its passage forgets it.
- A click on a button right after a name was typed in a list, such as an author or a tag, is no longer
  lost.
- A button that copies says when the browser refuses.
- Sources that only found a book by its title no longer replace the publisher or the date that its
  file gives, even when several of them agree.
- When the AI chooses between dates, the day or the month that was known is kept.
- Choosing an annotation, or following a link of a PDF, keeps the place where you were: *Back to where I
  was* goes there.
- The cleaning of an EPUB keeps the images whose address is written with `\`, as some programs for
  Windows do. That of a comic keeps the comment of its archive.
- Replacing or removing the file of a book, or deleting an account, no longer fails now and then while
  the text of a book is being read. An answer of which nothing is read for five minutes ends,
  exports too.
- Files and exports stop being sent once their reader lost access to the library.
- Removing two files of a book at the same time can no longer leave it without any.
- API: `HEAD` also works with parameters in the address.
- A password link leaves the screen once the account is deactivated, or has another address: it was no
  longer good. Saving the settings of registration only changes what was changed there.
- One person can receive 16 files at the same time, and the server has 2,000 connections at most.
- A comic in a solid RAR archive no longer unpacks all its pages again for each one.
- Changing the name of an account no longer puts back its address or its role, when someone else had just
  changed them.
- A comic whose file names are in an old encoding, such as Shift-JIS, is left as it is: the cleaning
  wrote a part of them in another way, and other programs then showed the pages in another order. Names
  in UTF-8 that do not say so are now all marked as such, for the same reason.

## [0.0.2] - 2026-12-30

The database is updated when the server starts: make a backup first, which is needed to go back to
0.0.1. Downloading `docker-compose.yml` again is optional.

### Changed

- When the page is reloaded, the same libraries, filters, search and books are on screen. Opening
  Rayonne again on the same device shows the last libraries that were chosen. Signing out forgets
  all of it.
- Deactivating an account first tells which libraries nobody could manage any more.
- Links and tokens can be copied with their button without HTTPS too.
- EPUBs that 0.0.0 could not read are read again by themselves, once, with their length, ISBN and
  cover.

### Fixed

- A file is no longer told to be unreadable when the server was only short of memory, and a cover
  waits when the storage refuses it.
- An EPUB with a document type can be cleaned, and one that mentions it in a comment can be read.
- Words typed with separate accents, as some keyboards and programs do, are highlighted.
- One long text that takes a proxy too long no longer stops the search by meaning for the others.
- A wrong date in the filters is told when suggestions are asked for many documents.
- An export to Calibre has a number for each new book, even if one had the largest number.
- Files can be stored on network disks that refuse to flush a folder.
- The dialog of a book refuses a second identifier of the same type, rather than drop it without a
  word.
- When an answer takes more than 30 seconds, it no longer closes a dialog that was opened since, and
  its failure is told.
- A password link that was not copied stays when the account is saved or deactivated.
- Closing the tab while a note is being typed in the reader asks first, and closing the book saves it.
- In French, signs such as « : » and « ? » no longer start a line.

## [0.0.1] - 2026-12-30

The database is updated when the server starts: make a backup first, which is needed to go back to
0.0.0. Downloading `docker-compose.yml` again is optional.

### Added

- An icon for the tabs and bookmarks of browsers, and for the home screen of phones and tablets.
- *Administration → Accounts* lists the invitations that wait for an answer. A global
  administrator can cancel one: its link stops working at once.
- The price of an AI model and the password of the mail server can be removed.
- An invitation link opened while someone is signed in says so, and offers to sign out.
- The members of a library show whose account is deactivated, and deleting an account tells which
  libraries would be left with only deactivated administrators.
- The guides name the browsers that work.
- Joining names tells which of them the library does not have.

### Changed

- The log of the cleaning tells a file that takes too long, too much memory or stops on an error
  from one that is too large. When the images of a file take more than three hours, the others
  stay as they are.
- `docker-compose.yml` names the images of the database and of the vector server with their
  digest: they only change with a new version of this file.
- The page of a book only shows the present size of each file, no longer the space saved when
  the server made it smaller.
- The OPDS catalogue gives large libraries in pages of 100 books, which reading applications
  follow by themselves.
- Clearing a rating asks before it deletes the review, and so does deleting a highlight that has
  a note, a view or a catalogue.
- When three imports are in progress, the others say that they wait for their turn.
- Links of an EPUB to web sites open in another tab, and *Back to where I was* takes you back
  after a link inside the book.
- A document that is entirely on screen becomes *Read* by itself, and so does a PDF of one page
  once you reach its end.
- Dialogs stay open until their request ends, so that a failure is always told. After 30 seconds
  without an answer, they can be closed.
- *Indexing* gives the reasons of failures in the language of the interface.
- Downloading the recovery codes no longer counts as keeping them: copy them, or tick the box.
- Invitations are removed 30 days after they ended or were accepted.
- The passages that assistants get from searches count in their limit of text.
- `rotate-master-key` and `recover-files` update the database first, as the server does when it
  starts.
- Undoing a completion keeps what someone confirmed, and *Confirm* only confirms the values that
  were on the screen.
- A move is refused when the other library would have more than 1,000 custom columns.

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
  chapters protected by DRM are recognised whatever their name. *Try failed files again*, in
  *Indexing*, reads the text of
  those that failed before.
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
- The reader says when your place could not be saved, and sends it again. A highlight that could
  not be saved can be sent again without selecting the passage.
- In an EPUB, a deleted highlight disappears at once, highlights no longer get darker, one that is
  no longer in the file does not break the page, links on images work, and pages can be turned from
  a note.
- An EPUB with a missing file shows its other images, fonts and styles correctly. An open one
  follows the theme of the system, and keeps its place when the window is resized.
- The interface works in older versions of Safari.
- Closing the tab during an edit or an upload asks for a confirmation, answers typed in *To check*
  are not lost without a question, and a review being typed is saved when the record closes.
- Links of passwords and invitations, and a first API token when a second one is made, no longer
  disappear before they are copied. Removing a key keeps the other edits of the form.
- Actions on many documents only count those on screen: not a selection hidden by the carousel or by
  a search, nor a list that could not be loaded.
- When a cover is refused, the record shows the texts that were saved. The last of two covers or
  ratings is the one kept.
- An issue moved to another publication no longer takes the frequency or the ISSN of the former one,
  and volumes 1.5 and 15 of a series are two different proposals.
- *Names* no longer leaves out a name that was typed but not accepted.
- Errors of background works go away once they are over, those of actions stay, and those of an import
  no longer show under another library.
- Books that the vector service refuses are counted among the failures, and sent again after a
  change or *Try again*. One refused or slow text no longer holds the others back.
- Words written with separate accents are found in files indexed from now on.
- A page after the last one of a search still tells how many results there are, dates that are not
  dates no longer give an internal error, and recommendations that take long show what was found.
- Identifiers and articles that came while a window was open are no longer lost, changing the colour
  of a note keeps its text, and custom columns of comments no longer show HTML tags.
- A library can no longer be left with only deactivated administrators when a member leaves or loses
  this role.
- A wrong port of the mail server is refused, and spaces around email addresses are ignored.
- An export link stops working when whoever made it loses their rights, and a token can be reduced
  after its owner lost a library.
- Assistants read the right file when they ask for a page or a chapter. Those whose access has ended
  are no longer listed.
- API: `HEAD` works wherever `GET` does, `changes` refuses impossible cursors, and parts that are too
  large have their own error.
- A wrong master key is refused before the database changes, and an interrupted change of key only
  goes on with the same new key.
- A file that cannot be removed no longer stops the removal of the others.
- After a restart of the database, two processes no longer do the background work at once.
- Imports from Calibre accept texts with a NUL character and two columns of the same name, no longer
  change the type of a column, and show their report when two books look the same.
- An import that waits for an access ends when its person may no longer import.
- Exports to Calibre no longer fail because of odd ratings, numbers or dates, very long names, an
  image named `cover`, or a file replaced meanwhile. One whose download stalls frees its place after
  30 minutes.
- Very long names can be told to be different, and names have the same limit everywhere.
- A new series no longer gets the number of the former one, and an edit made during a merge of the
  same names no longer fails.
- The numbers of books of requests to the sources are right, and the button to review them no longer
  disappears for older ones.
- A source, a cover or a database that fails for a moment no longer spoils a completion or a request.
- Existing newspapers can be completed with only the catalogues of periodicals.
- Cleaning an EPUB keeps images whose address is in another encoding or has an escape.
- Scanned pages are tried again later when the server lacks memory, wait when their language was
  removed, and those of an EPUB no longer fail when many are read at once.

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

[Unreleased]: https://github.com/amigne/rayonne/compare/v0.1.0...dev-0.2.0
[0.1.0]: https://github.com/amigne/rayonne/releases/tag/v0.1.0
[0.0.2]: https://github.com/amigne/rayonne/releases/tag/v0.0.2
[0.0.1]: https://github.com/amigne/rayonne/releases/tag/v0.0.1
[0.0.0]: https://github.com/amigne/rayonne/releases/tag/v0.0.0
