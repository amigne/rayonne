# Adding books

Rayonne accepts EPUB, PDF, CBZ, CBR, AZW3, AZW, MOBI and PRC files. The format comes from the file
name, or from the `format` field of the API, and the content must match it. Only
CBZ and CBR may be mistaken for each other: this is common, and the book gets its
real format. The formats for Kindle keep the one of their name.

## Files of an existing book

`POST /api/books/{id}/formats` gives a book a file in another format, after the same
checks. The metadata of the file is not used. If the book has a file in this format, the
API answers `format_exists`, unless the request has `replace=true`; if another book of the
library has the same file, it answers `file_elsewhere`, unless it has `elsewhere=true`. A
file that is replaced is removed from the storage.

## Refused files

The API answers with a message and a code, which the interface translates.

| Code | Reason |
| --- | --- |
| `unsupported_format` | not one of these formats |
| `wrong_content` | the content is something else, such as a renamed program, or a PRC file that is a program for Palm |
| `damaged` | the archive cannot be read, or an EPUB has no package document |
| `no_images` | a comic without images |
| `volumes` | one part of a RAR archive cut in several |
| `archive_limits` | more than 20,000 files, or more than 4 GiB once unpacked, 1 GiB for a solid RAR archive |

Files larger than `RAYONNE_MAX_UPLOAD_BYTES` (200 MiB by default) get a `413`: see
[Large files](#large-files).

These checks tell what a file is, not that it is harmless: Rayonne is not an
antivirus.

A PDF that asks for a password, and an archive that is encrypted or uses a RAR
feature Rayonne does not know, are accepted without metadata. Other programs can
open them once downloaded.

## Large files

`RAYONNE_MAX_UPLOAD_BYTES` limits the files sent from the browser or with the API, in bytes.
It can be raised without giving more memory to the server, which only needs room in its
temporary folder: a file of more than 64 MiB is received there. A proxy in front of Rayonne
often has a limit of its own. [Imports from Calibre](calibre.md) have no limit.

Whatever their size, files can be stored, read online and downloaded. What the server does with
them in the background has limits, beyond which a file is left as it is and the others go on:

| Step | Limit |
| --- | --- |
| Making it smaller | 512 MiB |
| PDF with text, made from a scan | 512 MiB; the page of the book says so |
| Reading a comic online | archives of 20,000 files and 4 GiB once unpacked (1 GiB for a solid RAR archive), pages of 192 MiB (64 MiB in a RAR archive older than RAR 5 that can only be read whole), a minute to unpack a page, and 20 seconds of processor time for a page of a RAR archive older than RAR 5 |
| Text, chapters and pages of a PDF | the time that its tools may take |

Each of these steps has one file at a time, in a temporary file if it is larger than 64 MiB. A comic
is not taken whole to be read online: only its list of files, then the pages asked for, are fetched
from the storage. Three kinds of files take longer. A solid RAR archive is fetched up to the page
asked for. An archive that is not built as they usually are, or a file encrypted by the first versions,
is fetched whole. The files of a CBR are listed in the background after it is added, and this list is
kept encrypted in the database.

A page larger than 16 MiB is unpacked in the temporary folder, not in memory, and those larger than
64 MiB one at a time. One that gives more than its archive says, or that packs 50 times smaller, which
no image does, is refused.
When less than 256 MiB would be left in the temporary folder, the step waits and is tried again
later. See [the room and the memory needed](deployment.md#memory-and-temporary-files).

## Files for Kindle

Browsers cannot show AZW3, AZW, MOBI and PRC files. Behind these names, there are two formats: the older one,
MOBI, and the newer one, KF8. The content tells which one it is. A file that holds both is read from
the newer one, which is laid out better, and is a single format of the book. In the background, soon after such a file is added, the server
makes an EPUB from it, the *version for reading*. The reader, the search, the table of contents and the
ISBN use this version. It is encrypted like the other files. It is not a format of the book: lists,
exports, OPDS and the API do not have it, and downloads give the file that was added, byte for byte.

- The files that libraries already had from Calibre are treated too, after those that were just added.
- The version is made again when an update of Rayonne reads these files better. The former one
  serves until then, and reading places stay.
- It is deleted with its file. Its size is not counted in that of the book: administrators see
  the total for a library under **Indexing**.
- **A protection is never removed.** A protected file is kept, with the metadata that it still shows, and
  can only be downloaded. The page of the book says so.
- The conversion has a process of its own, with the limits given below for EPUB files, and is tried three
  times. A file that cannot be read can be tried again under **Indexing**.

The most recent format of Amazon, KFX, is not accepted.

## Making files smaller

After a file is added, in any way, the server looks for what it can leave out of it. So
it does, once, for the files that were there before, the newest first, and for those in
the trash. It works in the background on one file at a time, and goes on after a restart.

In an EPUB:

- files that the book does not use are left out, except those that the standard gives a meaning. A
  file is used when the reading order, a table of contents, the cover, the metadata or another file
  that is used leads to it. To be in the list of the files (`manifest`) is not enough, and the line
  goes with the file. All the listed files of a book with scripts stay, since a script could look for
  them, and so do those whose line is unusual;
- identical images, fonts and style sheets become one file, and what refers to them is
  changed. It is not done in books with scripts, which could look for them.

An EPUB file inside another one is another book, whatever its name, and is never removed as useless:

- it is added to the library as a document of its own, with its own metadata and cover and the tag
  `SYSTEM:Embedded`, then leaves the file that held it. It is cleaned in turn, so that all levels are
  taken out;
- if the library already has this file, nothing is added. If it only has it in its trash, which can be
  emptied, it also stays in the file that holds it;
- if something in the book leads to it, it is added and also stays in the file;
- it stays if it cannot be read as a book, or if the document that holds it is in the trash. It is then
  taken out once that document is restored;
- the file changes only once the new documents are saved. 100 are taken out of a file at once, and 500
  or 5 GiB from all those inside each other, over 30 levels at most. The others stay.

Files that were already cleaned are only looked at again when someone asks for it, except the EPUBs
that a former version left as damaged: an update can look at them once more. The space that is
gained in the file that held another is then used by the new document.

In a CBZ, only what systems and programs leave behind is removed, such as `Thumbs.db` or
`__MACOSX`. In both, PNG and JPEG images are compressed better, and BMP images
become PNG images. JPEG images need `jpegtran`, from the `libjpeg-turbo-progs` package,
which the Docker image includes. Without it, they stay as they are.

Nothing of this loses quality. Before it replaces the original, the new file is compared
with it: same text, chapters, table of contents, metadata and order of the pages, same
pixels in each image, and references that lead to the same places. If anything differs, or
if the new file is not smaller, the original stays. So do files that are signed,
protected, damaged or larger than 512 MiB, those whose files share their content, and PDF, CBR and Kindle files. In doubt about a part of a file, it is kept.

Each file is cleaned in a process of its own, with 4 GB of addresses beyond its size and six
hours at most. A file that needs more is left as it is, with the result `failed`. Its images take one
hour at most: those that are left then stay as they are.

The original is removed from the storage about an hour later. The SHA-256 of both files are
kept, so that either is recognised when it is added again.

### Doing it again, and the log

The administrators of a library, and nobody else, can clean its files again, all of them
or those of chosen books:

- `POST /api/libraries/{id}/cleaning` starts it, `…/cleaning/stop` stops it, and
  `GET …/cleaning` gives its progress. A library has one at a time. Books added in the
  last day go first; then libraries take turns, together with the files that wait by
  themselves.
- With `"simulation": true`, it changes nothing, and says what a cleaning would do. It goes down
  into the EPUB files that would be taken out. `GET …/cleaning/log?simulation=true` gives the result,
  until the next cleaning or simulation of the library.
- `GET …/cleaning/log` gives what was decided the last time that each file was looked at,
  asked for or not. A decision has a `code`, such as `removed_unused` or
  `image_not_smaller`, which the interface translates, the name of a file in the archive,
  and sizes, or the `book` that an EPUB file inside became. A file that was left alone has a `result` that says why: `format`,
  `protected`, `signed`, `damaged`, `too_large`, `names` when those in the archive are in an old
  encoding, such as Shift-JIS, that nothing tells, `failed` when it took too long or too much
  memory or stopped on an error, `refused` with what the last check found,
  `unavailable` when storage failed, or `interrupted` when its cleaning was
  stopped three times, by a restart or for want of memory.

The log is in the database, and is deleted with the book. It keeps 2,000 decisions for each
file, and says how many are missing beyond that. The logs of the server do not have these
names.

## Metadata

| Format | Read from |
| --- | --- |
| EPUB | package document: title, authors, language, publisher, description, subjects, date, identifiers, Calibre series, cover |
| PDF | document information and XMP: title, authors. Cover: first page |
| AZW3, AZW, MOBI, PRC | its own records: title, authors, language, publisher, description, subjects, date, ISBN, cover |
| CBZ, CBR | `ComicInfo.xml`: title, series and number, writers and pencillers, language, publisher, summary, genres and tags, date, and whether it is a manga. Cover: first page |

A language that is not [one that Calibre knows](calibre.md#languages) is left out.

EPUB, comics and files for Kindle are read in a process of their own, with 2 GB of addresses beyond the size of the file and 2 minutes of processor time at most. A file that needs more is refused.

Without a title, the file name is used. That is also the case when a PDF only has
the name of its source file, such as `Microsoft Word - report.doc`.

PDFs need `pdfinfo` and `pdftoppm`, from the `poppler-utils` package, which the
Docker image includes. Without them, PDFs are accepted without metadata.

Covers are stored as JPEG images of at most 1200 × 1600 pixels.

Calibre imports do not go through these checks: they keep all formats and use the
metadata of Calibre.
