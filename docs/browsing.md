# Browsing a library

## Types of documents

Each document has a `type`: `book`, `comic`, `manga`, `newspaper` or `magazine`. A manga is a comic that
is read from right to left, and nothing else differs: sources and source modules know it as a comic. The
API and the database call all of them books.

- A new document whose file is a CBZ or a CBR is a comic, or a manga if the `Manga` field of its
  `ComicInfo.xml` is `Yes` or `YesAndRightToLeft`. Any other one is a book.
  The background work can then find that a book is
  [an issue of a newspaper or a magazine](metadata.md#newspapers-and-magazines), if the library
  completes its new documents.
- After that, only people who can write to the library change it, with
  `PATCH /books/{id}`, or `PUT /libraries/{id}/books/type` for several. Files that are
  added or replaced never do. Nothing else in the record changes. A document that is completed by itself is
  looked for again, except between `comic` and `manga`.
- It gives the direction of reading of comics and manga, until a reader chooses another one for a document
  (`PUT /books/{id}/reader-settings`, where `rtl` is null for that of the type). That of an EPUB comes first
  from its file.
- An OPDS catalogue gives it as a category of each entry, whose scheme is
  `urn:rayonne:type`.
- [Calibre](calibre.md#what-calibre-has-no-field-for) gets it in a custom column.

## Filters

A book is shown if it meets every criterion that is set. Within a criterion, any
of the values is enough: *author* Hugo or Dumas, **and** *format* EPUB.

| Parameter | Meaning |
| --- | --- |
| `type` | `book`, `comic`, `manga`, `newspaper` or `magazine` |
| `author`, `series`, `tag`, `publisher` | Exact names, as given by `/libraries/{id}/suggestions`. `author` finds all the people of a comic |
| `publication` | Names of newspapers or magazines, as given by `/libraries/{id}/publications` |
| `frequency` | `daily`, `weekly`, `monthly` or `other`: that of the publication |
| `language` | Codes such as `fra`, or [other ways of writing them](calibre.md#languages) |
| `format` | Codes in use in the library, such as `EPUB` |
| `isbn` | With or without hyphens. ISBN-10 and ISBN-13 are the same |
| `identifier` | Another identifier, such as `doi:10.1000/182` |
| `sha256` | That of a file, as it was sent or as it is now |
| `status` | The user's own reading status: `unread`, `reading` or `read` |
| `rating` | Lowest rating, up to 5 |
| `added_from`, `added_before` | Moments between which the book was added; the second is not included |
| `published_from`, `published_before` | The same for the day of publication, as `YYYY-MM-DD` |
| `to_check` | `true` for the books and comics that have [doubtful values](metadata.md#new-books-by-themselves) |

They are repeated to give several values, and work for the list of books
(`GET /libraries/{id}/books`) as for the search (`GET /libraries/{id}/search`):

    /api/libraries/{id}/books?author=Victor+Hugo&author=Alexandre+Dumas&format=EPUB

The **rating** of a book is the user's own overall rating. Without one, it is the
average of those shared with the library, then the rating that came from Calibre.
Private ratings of other people never count.

## People of comics

`roles` in `GET /books/{id}` gives the names by role: `writer`, `artist`, `inker`, `colorist`,
`letterer`, `cover_artist` and `translator`. They come from `ComicInfo.xml`, where the artist is
the `Penciller`, or from the people who edit the comic. `authors` has the main ones: writers,
artists, and people whose role is not known. An OPDS catalogue gives the others as contributors.

`PATCH /books/{id}` takes `roles`, `authors` or both:

- `roles` replaces all the roles. Writers and artists are added to the authors, and people
  without a role stay;
- `authors` alone replaces the authors: those who are no longer there lose their role of writer
  or artist, and the others keep theirs.

Books keep their roles if they were comics, but the interface only shows them for comics.

## Newspapers and magazines

The name of a publication is the `series` of its issues. The rest is in `issue`, in
`GET /books/{id}`, in lists and in search results, where it is null for books and comics:

| Field | Meaning |
| --- | --- |
| `publication` | The same as `series` |
| `frequency` | `daily`, `weekly`, `monthly` or `other`, or null. That of all the issues |
| `issn` | That of the publication, such as `0395-2037`, or null |
| `number` | A text, such as `12-13` |
| `date` | Only what is known: `2026-03-12`, `2026-W11` (weeks of ISO 8601), `2026-03` or `2026` |
| `edition` | Such as `Lausanne` |
| `title_built` | The issue has no title of its own: `title` is made from the rest, in no particular language |

`PATCH /books/{id}` takes `issue` with `number`, `date`, `edition`, `frequency` and `issn`: those that are
absent stay, and an empty text removes one. An empty `title` makes one from the rest.

- The frequency decides which dates are accepted: a day for a daily, a week or a day for a weekly,
  a month or a day for a monthly, and any of them otherwise. Dates that were there before the
  frequency changed stay, until someone changes them.
- `pubdate` is the first day of a week, a month or a year: this is what sorting and filters use.
- Titles have the date before the number for newspapers and weeklies, and the number first for
  other magazines.
- Authors are kept, but not given, except in `GET /books/{id}`.

`sort=series` sorts issues by date, then by number (2 before 10), then by edition. Those without a
date come last.

`GET /libraries/{id}/publications` lists the publications, and `GET /libraries/{id}/periods` the
months when issues came out, with how many there are. Both take the filters, and the latter ignores
the period among them. `/publications` and `/periods` do it for several libraries.

An OPDS catalogue gives all this as categories, with the schemes `urn:rayonne:publication`,
`urn:rayonne:frequency`, `urn:rayonne:issue-number`, `urn:rayonne:issue-date` and
`urn:rayonne:issue-edition`.

## Contents

`GET /books/{id}/contents` gives what is inside a document:

- `chapters`, for each EPUB, PDF or file for Kindle that has a table of contents: `title`, `level` from 0, and
  `location`, which is `{page}` in a PDF, `{spine, href, anchor}` in an EPUB, or null if the file
  does not tell. The location is that of [search results](search.md#how-it-works), with the
  `anchor` of an element instead of an offset.
- `articles`, for a newspaper or a magazine: `title`, `authors`, `section` and first `page` in the
  file. `PUT /books/{id}/articles` replaces them all, in the order given.

The server reads the chapters in the background, as it does for [the text](search.md#how-it-works):
`book_formats.contents_key` equals `object_key` once a file is done. It keeps at most 2,000 chapters
of 8 levels, with titles of 300 characters. A damaged table is left out and reported in the log;
the book can still be read. For an EPUB with two tables, the older one (NCX) is used when the newer
one gives nothing. The outline of a PDF is read by `pdftohtml`, from `poppler-utils`.

Authors of articles are only there: they are not among the authors of the library. If an issue
becomes a book, its articles are kept but no longer given.

## Sorting

`sort` is `title`, `author`, `series`, `publisher`, `published`, `added`, `pages`,
`rating` or `status`, and `order` is `asc` or `desc`. Titles are sorted without their leading article,
as in Calibre. Books without a value (no series, no rating) come last in both
directions.

## Reading status

Each user has their own status for each book; nobody else sees it, and it is not
in the audit log. Opening a book makes it *reading*, and turning its pages to the end makes
it *read*. It then stays *read*, even when it is opened again, until the user
changes it on the page of the book.

Other applications tell that the end was reached with `finished` in
`PUT /books/{id}/position`.

## Several libraries

`GET /books`, `/search` and `/suggestions` work like those of one library, for
all the libraries of the user, or for those given by `library` parameters:

    /api/books?library={id}&library={id}&format=EPUB

Libraries that the user cannot access are left out. Each book tells its
`library_id`.

A **catalogue** is a set of libraries that a user saved under a name
(`/catalogues`). It only holds libraries they are a member of, and the database
removes a library from their catalogues as soon as they lose access to it. A
catalogue may end up empty; getting the access back does not fill it again.

A **view** is a mode, with its filters and sorting, saved under a name
(`/views`). It works with any library or catalogue. Both are personal.

## Hidden libraries

Each member can hide a library from their own account (`library_members.hidden`). The server then
leaves it out of all that it answers to their sessions, as if they were not a member: see
`backend/src/auth/hidden.rs`. `POST /api/me/hidden/show` takes the password of the account and shows
all of them, for this session only, during the delay of the account.

A page tells every half minute what it has open, with `POST /api/me/hidden/open`. A hidden library
that is open at the end of the delay stays shown until no page has it open, or until pages say
nothing for 150 seconds. `POST /api/me/hidden/hide` hides them whatever is open. API tokens, OPDS and
MCP never reach them. A new query that reads libraries must use `AuthUser::only_libraries`, or
leave out `AuthUser::hidden`: a test asks all the routes that read something.

## Large libraries

The list is loaded by parts of 100 books, for what is on screen only, and the
page only holds these books. The scroll bar still covers the whole library.

Time taken by the database for a page of a library of 50,000 books, on a
development machine:

| Request | Time |
| --- | --- |
| First page, by title, author or date added | < 1 ms |
| Last page, by title | 260 ms |
| First page, by series, status or rating | 70 to 270 ms |
| Number of books, without a filter | 20 ms |
| Number of books, by status or rating | 130 to 230 ms |
