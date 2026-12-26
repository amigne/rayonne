# Adding books

Rayonne accepts EPUB, PDF, CBZ and CBR files. The format comes from the file
name, or from the `format` field of the API, and the content must match it. Only
CBZ and CBR may be mistaken for each other: this is common, and the book gets its
real format.

## Files of an existing book

`POST /api/books/{id}/formats` gives a book a file in another format, after the same
checks. The metadata of the file is not used. If the book has a file in this format, the
API answers `format_exists`, unless the request has `replace=true`; if another book of the
library has the same file, it answers `file_elsewhere`, unless it has `elsewhere=true`. A
file that is replaced is removed from the storage.

## Refused files

The API answers `400` with a message and a code, which the interface translates.

| Code | Reason |
| --- | --- |
| `unsupported_format` | not one of the four formats |
| `wrong_content` | the content is something else, such as a renamed program |
| `damaged` | the archive cannot be read, or an EPUB has no package document |
| `no_images` | a comic without images |
| `volumes` | one part of a RAR archive cut in several |
| `archive_limits` | more than 20,000 files, or more than 4 GiB once unpacked |

Files larger than `RAYONNE_MAX_UPLOAD_BYTES` (200 MiB by default) get a `413`.

These checks tell what a file is, not that it is harmless: Rayonne is not an
antivirus.

A PDF that asks for a password, and an archive that is encrypted or uses a RAR
feature Rayonne does not know, are accepted without metadata. Other programs can
open them once downloaded.

## Metadata

| Format | Read from |
| --- | --- |
| EPUB | package document: title, authors, language, publisher, description, subjects, date, identifiers, Calibre series, cover |
| PDF | document information and XMP: title, authors. Cover: first page |
| CBZ, CBR | `ComicInfo.xml`: title, series and number, writers and pencillers, language, publisher, summary, genres and tags, date. Cover: first page |

A language that is not [one that Calibre knows](calibre.md#languages) is left out.

Without a title, the file name is used. That is also the case when a PDF only has
the name of its source file, such as `Microsoft Word - report.doc`.

PDFs need `pdfinfo` and `pdftoppm`, from the `poppler-utils` package, which the
Docker image includes. Without them, PDFs are accepted without metadata.

Covers are stored as JPEG images of at most 1200 × 1600 pixels.

Calibre imports do not go through these checks: they keep all formats and use the
metadata of Calibre.
