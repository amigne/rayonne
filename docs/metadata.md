# Completing the record of a book

People who can edit a book can look for what its record lacks, with "Complete the
record" on the page of the book. Nothing changes until they have reviewed what was
found: the current value and those of each source are shown side by side, with a
link to where they come from. What is chosen can be corrected, and only that is
saved, as an ordinary edit that appears as such in the audit log.

| Field | Open Library | National libraries | Grand Comics Database | Google Books | AI |
| --- | --- | --- | --- | --- | --- |
| Cover | yes | no | no | no | no |
| Authors, if there are none | yes | yes | yes | yes | yes |
| Roles of the people of a comic, if it has none | no | yes | yes | no | no |
| Description | yes | when there is one | no | no | written for the occasion |
| Tags to add | yes | no | no | yes | yes |
| Series and number | yes | when it is sure | yes | no | yes |
| Publisher, date, language, ISBN | yes | yes | yes | yes | yes |

The Grand Comics Database is only asked about comics, manga included.

A value that several sources agree on is shown once, with all of them. One that
only the AI gives is marked as such. Models make mistakes, above all about dates,
publishers and ISBNs.

A public source is asked by ISBN, then by title and author if it does not know
it. In the second case it can be another edition, so only missing fields are
filled in. The dialog names the book that was found.

Each source is asked separately: one that is out of order does not block the
others.

A national library knows best the books in the language of its country. When the
language of a book is known, only the library of this language is chosen at first in
the dialog, and the others can be added. A batch asks the others only when no source
knows the book.

## New books, by themselves

Once a new book or comic is cleaned and its ISBN looked for, the server asks the public sources
about it in the background, and fills in its record. Newspapers and magazines have
[rules of their own](#newspapers-and-magazines). Google Books is left out, since its answers may not
be kept. An AI only takes part
[to choose](#when-the-ai-chooses). The administrators of a library can
turn this off, in "Automatic completion", under "Manage".

The rules are fixed (`backend/src/complete/decide.rs`), and for each field:

1. What someone wrote, or confirmed, is never replaced. The same goes for what comes from Calibre:
   only empty fields are filled.
2. Sources found by the ISBN come first: they are about this edition. If they agree, or if two or
   more of them say the same against one, their value is written.
3. When a book is only found by its title and author, what is common to all editions is written if
   two sources agree, or if one agrees with the file. The publisher, the date and the ISBN can be
   those of another edition: they are doubtful.
4. An ISBN that is not sure is never written, only proposed.
5. If the sources that know the ISBN all give another title and other authors than the file, the
   ISBN may be wrong, however many they are: the title and the authors stay, and what these sources
   say is doubtful. The same goes for another title of the same authors, when one more source knows
   the book of the file.
6. When the file does not tell its language, that of the ISBN counts: a translation that is only
   found by its title is another book.

`backend/src/complete/known_books.json` holds known books with their right values, some of them with a
wrong ISBN. Before changing these rules, or the question to the AI, measure with the real sources:

```bash
cargo test --locked measure_with_real_sources -- --ignored --nocapture
```

With `RAYONNE_AI_PROVIDER` and the variables that go with it, the AI takes part. This sends the ISBN,
title and authors of these books to the sources, and what they answer to the AI, which can cost money.
The choices of an AI have not been measured yet (December 2026), only the fixed rules.

A date says only what is known: a day, a month or a year alone. Files, sources and the AI are read this
way, and nothing is completed with "01". A date that says more completes one of the same year or month
that says less, and never the contrary. Two days of the same year are two different dates, and the choice
between them is doubtful. A date that someone set to "Unknown" stays empty.

A doubtful value marks the book as "To check". The mark is only shown to those who can edit the book,
and never leaves the server: exports do not have it. Its page tells why, with the
values of each source, for someone to choose one, write another, and confirm. The reasons are:

| Reason | Meaning |
| --- | --- |
| `disagree` | Sources, or a source and the file, do not say the same |
| `edition` | It can be that of another edition |
| `alone` | A single source has it, and it was found by its title |
| `several` | The file names several ISBNs |
| `missing` | No source has what every book should have |
| `not_found`, `unanswered` | No source knows the book, or some never answered. This is about the whole record |
| `periodical` | It seems to be an issue of a newspaper or a magazine |
| `publications` | Several publications have this name |
| `order` | The number and the date do not follow those of the other issues |
| `duplicate` | The library already has this issue |

The record tells where each value comes from: the file, the sources with the day, or a person. The
values from before are kept, and can be brought back for a book, or for all those of an import,
except what someone changed since. The audit log has an entry for each book that was changed.

- Books added alone go first. Those of an import follow, and only get what they lack.
- When a source is out of order, the book waits for up to a day, with a longer pause after each
  try. The sources that had answered are not asked again. One that refuses what it is asked would do so
  again: the book does not wait for it, and the sources of other countries are asked.
- Books that were there before are not completed unless an administrator of the library asks for it,
  for all those shown by the filters or for some of them.

`GET /libraries/{id}/books?to_check=true` lists the books to check, and
`POST /books/{id}/confirm` confirms one. See `/api/docs` for the rest.

### Covers

A new book or comic also gets a cover that is good enough (`backend/src/complete/covers.rs`):

1. That of the file stays when it is good, even if a source has a larger one.
2. Otherwise that of Open Library takes its place. When it is not certainly the one of this edition,
   since the book was found by its title or Open Library only knows a cover of the work, the book is
   to check.
3. Otherwise Rayonne makes one, from the title and the authors.

The cover of an EPUB is the image that its package document names. When it names none that can be
read, the first of these that gives a good image is used (`metadata::epub_cover`):

1. the page that it names as the cover, or that its `guide` does, if this page shows a single image;
2. the first page in the order of reading, if it shows a single image and no text;
3. the image whose identifier or file name is `cover`.

The EPUBs of books without a cover are looked at in the background, once for each file, so that
those added before 0.0.1 get theirs (`backend/src/looks.rs`).

A cover is not good enough when one of these is true (`cover::flaw`):

| Flaw | Limit |
|---|---|
| It is small | less than 150 pixels for its shorter side, or 200 for the longer one |
| It has not the shape of a cover | its height is less than half its width, or more than two and a half times |
| It is blank | more than 99.8% of it has the same colour, such as an empty page |
| It is a page of text | at least 15 lines of dark text across a light page without colours |

- What someone chose is never replaced, nor is a good cover from Calibre. A poor one from Calibre is
  only replaced by a better one, never by one that Rayonne makes.
- The cover before is kept: "Previous cover", on the page of a book, brings it back, and again to
  change one's mind. Only one is kept.
- Made covers are drawn by the interface, so they always have the title and the authors of the book,
  in any alphabet. They are not stored: a real cover replaces them as soon as there is one, and
  neither exports to Calibre nor reading apps get them, since those make their own.
- When someone writes the ISBN of a book without a cover, the sources are asked again.
- When someone corrects the ISBN, the title, the authors or the type of a document that still waits, what the sources and the
  AI said of the former one is forgotten, and they are asked again. With another series, only the AI is.
- The covers of the BnF are not used. The licence of its records does not say that it applies to
  images, which can belong to publishers.

#### Choosing a cover

*Edit metadata* offers the images that can be the cover of a document, each with its source. Nothing
is saved before the form is.

| Source | Which image |
|---|---|
| EPUB, and files for Kindle | the cover that the package names, and the first image that a reader sees |
| Comic | the page of the type `FrontCover` in `ComicInfo.xml`, and the first page |
| PDF | the first page, and the first image inside it, unless this image is the page itself |
| Sources | Open Library and the source modules, once the person asks for them |
| Address | an image of a public website |

- An image that only is an ornament does not count as the first one: its shorter side has less than 150
  pixels, or its longer side less than 200. The same image is offered once.
- Images are taken out of files in the separate process that reads files (`backend/src/inside.rs`).
- For an address (`outside::Visitor`), only `http` and `https` on their usual ports are accepted, for a
  server that has a public name. This is checked again at each redirect, and the connection uses the
  addresses that were checked: neither a redirect nor the DNS can lead to the network of the server.
  There are no cookies and no passwords. It takes 15 seconds at most, and each person can ask for 60
  addresses in an hour.

### When the AI chooses

If the administrator has set up an AI, it settles what the rules above leave open. The
administrators of a library can do without it, in the same place.

- It gets the record, the values of each source with a number, and how each source found the book.
  It answers with the number of a value for each field, or that it cannot tell. The server refuses
  anything else, so **no fact comes from the AI**: each one is in a source or in the file.
- When it is sure, the book is not marked. When it is not, its choice is saved and marked. When it
  cannot tell, the rules above apply.
- It is not asked about what can be that of another edition: publishers and dates of a book found by
  its title, and ISBNs, stay to check.
- It writes a summary and tags when no source has any, for books that at least one source knows.
  They are marked as written by an AI. It takes the tags that the library uses first.
- It is asked once for each book, and only if there is something to choose or to write.
- It says nothing of a book that no source knows, unless the library asks for it: see below.
- When there is no AI, when it does not answer, or when its [monthly limit](#limits-of-the-ai) is
  reached, the rules are enough and the book does not wait. Tokens count for the person who started
  the work, or only for the whole server when a book was just added.
- What sources say is given as data. If a value contained instructions, the worst that could happen
  is the choice of another value of the list, or a wrong summary.

The page of the book tells which values the AI chose, and between which.

### Books that no source knows

No source knows some books and comics: small publishers, old editions, self-published works. The
administrators of a library can let the AI write their summary and their tags, with "Let the AI
describe the books that no source knows", in "Automatic completion". It is off at first, and needs
the AI of the option above.

- **Nothing can confirm what it writes.** The AI must first say whether it knows this very book. If
  it does not, or is not sure, nothing is written.
- It only writes the summary and the tags, never a title, a date, a publisher or an ISBN.
- It is asked once all the sources answered that they do not know the book. When one of them is out
  of order, the book waits as the others do; if it never answers, the AI is not asked.
- It is not asked without an author, when the title is only the name of the file, nor about what can
  be an issue of a newspaper or a magazine.
- These values are to check, with a reason of their own. The page of the book says that an AI wrote
  the description, also once someone confirmed it.
- When a source knows the book later, what it says replaces what the AI wrote and nobody confirmed.
  Undoing the completion of the book removes it too.
- Each book counts within the [monthly limits](#limits-of-the-ai). The estimate shown before
  completing books that are already there includes them, since it counts a question for each book.

## Many books at once

"Complete", in the "Manage" menu of a library, asks about all the books shown by the
current filters, or about those picked with "Choose documents". It can be limited to
books that lack something, such as a description.

- Before starting, it shows the number of books and an estimate of what the AI
  will cost. Nothing is sent until then.
- The work goes on in the background, even with the browser closed. It can be
  stopped; what was found by then stays. If a source is out of order, the batch
  waits, and tries again by itself.
- Only what a record lacks is asked for, and new tags. The books that got an
  answer wait in a queue, to be reviewed one after the other.
- **A batch never writes to a book.** What sources found is kept apart, and
  compared again with the book and the library when someone reviews it. Only what
  they accept is saved.
- Anyone who can edit the books of a library can start batches there, and review
  or stop those of others. A batch has 10,000 books at most, and a book is only in
  one batch at a time.

Google Books is not part of this, because its answers may not be kept until the
review.

Each source gets one request per second. Open Library gets up to three requests for a
book, so 1,000 books take up to an hour. The BnF often needs ten seconds to answer:
count at least two hours for as many books in French. With `RAYONNE_WORKER=external`, the worker and the
server each keep to this pace on their own, and need the same variables.

### Cost of the AI

The estimate comes from the tokens that earlier batches used with the same model.
For a model that has not been used yet, it is an order of magnitude: 2,000 tokens
for each book. The tokens really used are shown with the progress.

Prices of the usual Anthropic models are those of December 2026. For others, or
when they change, the administrator gives the price of the model in the
administration screen (0 for a server of one's own). The invoice of the provider is
the only reference.

### Limits of the AI

Each user can use 2 million tokens a month, about a thousand books, and all of them
together 10 million. The administrator changes these limits, or removes them, next to
the price of the model. Months are those of the calendar, in UTC.

- Batches and questions about a single book count, also when the batch is given up or
  the answer is of no use.
- When a limit is reached, batches wait. They go on by themselves the next month, or
  when the limit is raised.
- Before each question, the most that it can take is set aside: about 17,000 tokens.
  So work stops a little before the limit. All of it stays counted when the answer does not come in
  time, since the service may bill it. An answer has 16,000 tokens at most, whatever the service.
- When a server does not tell what it used, an estimate from the length of the texts
  is counted.

## The ISBN of a file

Only an ISBN tells the exact edition of a book. The server looks for it in each new file,
and in each one that replaces another, in the background:

- in the metadata: identifiers of an EPUB, properties of a PDF, and the `GTIN` field of the
  `ComicInfo.xml` of a comic, whose pages are images;
- then in the first and last pages of the text of EPUB and PDF files.

Its check digit has to be right. A number of 10 digits needs the word ISBN before it. Lists
of other books, such as "By the same author", are left out.

Books often name several ISBNs. The words around each one tell which edition it is:

1. that of the format of the file ("ePub" for an EPUB) wins;
2. then that of a digital edition ("ebook", "numérique"…);
3. then one that nothing describes. The metadata of the file count as such.

That of an edition on paper or in another format is never taken. When two are as likely,
none is sure: the server keeps both as candidates, and the book gets no ISBN.

An ISBN that someone wrote is kept, and one that someone removed does not come back. Books
that were there before this version stay as they are. The text of a book never leaves the
server for this.

## One way of writing

What new files and sources say is written in one way, by fixed rules (`backend/src/style.rs`),
without any AI. Applying them twice changes nothing more.

- **Titles** lose the author, the format, the name of a shop and mentions of edition, such as
  "(French Edition)". "Series, volume 1: Title" gives the title, the series and the number. The
  subtitle follows two points, with a space before them in French.
- **Capitals**: titles all in capitals or in small letters follow the usage of the language of the
  book, in French, English, German and Spanish. In French and English, usual capitals are also
  added to the others: "Le Petit Prince", "The Name of the Rose". Without a known language, titles
  keep theirs. Nothing tells names of people and places from other words: those of a title that
  was all in capitals may have to be corrected by hand.
- **People** are written "First Last", with initials as in "J. R. R. Tolkien", without dates or
  roles. Those joined in one text are separated when each part looks like a whole name.
- **Publishers** lose their city and their legal form, and **series** the number of the book.
- What catalogues add is removed: the point at the end of a title, the brackets around a publisher,
  the space of "L' étranger", the publisher among the authors, and the series that only has the title
  of its book.
- Titles are sorted without the article of the language of the book: "Étranger, L'".

A rule only applies when the form leaves no doubt. "1984", "SPQR" or "Simon & Schuster" stay as
they are. These rules never touch imports from Calibre, nor what people write.

## One spelling for each name

What sources propose is written as the library already does, whatever the case,
accents, punctuation or order ("Verne, Jules"). If it has several spellings, the
most used one wins. The same goes for the authors, series, publisher and tags of
uploaded files, but only when they differ by no more than this. Imports from Calibre
are kept as they are.

"Harmonise", in the "Manage" menu of a library, lists the names that seem to be the same
and merges them: every book concerned gets the name to keep, including those in the
trash. Other names can be replaced by hand, which is also how to rename one.

The name is then the choice of a person: the completion does not bring the former one back.

A merge cannot be undone. The audit log tells which names were replaced, and by
which one, but not which book had which.

## Newspapers and magazines

No public catalogue describes each issue: they only know the publication. A new issue is therefore
described from what it says of itself, by the same background work as books, in
`backend/src/periodicals/`.

**Recognising it.** These signs are looked for in each new PDF and EPUB:

- an ISSN, whose control digit must be right, or a barcode that starts with 977;
- the name of a publication that the library already has, or its ISSN;
- a date or a marked number in the name of the file, such as `n° 4123`;
- a line of the first page with the date or the number of the issue. Dates in sentences are those of
  articles, and do not count.

The type changes by itself if there is an ISSN or a known publication, and another sign. The same goes
for a file whose metadata name a publication, or that has such a barcode, and for one whose first page
has the name and the date of the name of its file. One sign alone leaves a book, to check. A document
with an ISBN stays a book, unless it has a known name and a date. So does an article with a DOI.
A type that someone chose, or that comes from the column of Rayonne in Calibre, never changes.

**Finding the publication.** Its ISSN, or else its name, is compared with those of the library. A
publication that is there is used as it is, and nothing is asked. For another one, the national
libraries, the ZDB and Wikidata are asked once, by ISSN, then by name and language. What they say of the
publication is kept with it: its ISSN, its frequency, and the publisher and the language of the issue. A
new publication is always to check. Once one of them knows the ISSN, those that do not answer are not
waited for. Undoing the completion of the issue takes back the ISSN and the frequency that it gave, unless
another issue was completed with them since.

**Describing the issue.** The number, the date and the edition come from the names of the files, the
metadata and the first page, in French, English, German and Spanish.

- The date must suit the frequency. `2026-12` is a month for a monthly, and a number otherwise.
- When there is none, the date stays empty, to check: that of the making of the file is never used.
- Values that differ are to check. An AI may choose between them, and gets the names of the files, their
  metadata and these values, never the text.
- A number and a date that do not follow those of the other issues are to check, and so is an issue that
  the library already has. Numbers can start again each year.
- No author and no ISBN is given to an issue.

**By hand**, "Complete the record" only offers the AI for an issue: the sources are catalogues of books,
and would give one with the same title. The AI is not asked for authors nor for an ISBN.

## What is sent

- To public sources: the ISBN, or the title, the first author and the language.
  The Grand Comics Database gets the ISBN, or the series, the number and the language, or the
  title.
  For a newspaper or a magazine that is new in the library, the libraries and the ZDB get its ISSN, or
  its name and its language, and Wikidata its ISSN.
  Recommendations also ask Open Library about authors and tags, see
  [recommendations.md](recommendations.md#what-is-sent).
- To source modules: the type, ISBN, title, authors, series, number and language.
- To the AI: the type, title, authors, series, publisher, date, languages, tags, ISBN
  and description, and the most used tags of the library. For an issue of a newspaper or a magazine,
  also the names of its files and their metadata.

The text of the book, its file, who asks, and what people read or write about it
are never sent. Requests come from the server, including those for covers, so
sources do not see the addresses of users. The dialog names the servers.

## Public sources

The global administrator chooses them in the administration screen, or with these
variables:

```
RAYONNE_GRAND_COMICS_TOKEN=
RAYONNE_GOOGLE_BOOKS_KEY=
```

With Docker, they are in `.env`.

**Open Library** (Internet Archive) is on by default and needs no account. As it
asks, Rayonne says its name, sends one request per second at most for the whole
server, stops for a while when told to, and keeps the answers: 30 days, or 2 days
for a book that was not found. The kept answers do not tell who asked.

**The national libraries** of France (BnF), Germany (DNB) and Spain (BNE) are on by
default, and need no account either. They describe what is published in their country
with care. They are asked through the SRU protocol, for records in UNIMARC (BnF) or
MARC 21, the formats that best separate the title, the people with their roles, the
publisher and the series.

- The [metadata of the BnF](https://www.bnf.fr/fr/conditions-de-reutilisations-des-donnees-de-la-bnf)
  are under the French Open Licence, which asks to name the source: Rayonne shows its
  name, with a link to the record. Those of the
  [DNB](https://www.dnb.de/businessmodel.html) and of the
  [BNE](https://www.bne.es/en/catalogs/linked-data-at-the-bne) are under CC0.
- None of them tells how many requests it accepts (December 2026). Each gets one per
  second at most, is left alone for a while when it says so, and its answers are kept
  as those of Open Library.
- The BnF describes its books in a new format since June 2026, but converts them: its
  catalogue still gives UNIMARC, and no change is announced for it.
- A book is looked for by its ISBN, with 13 and with 10 digits, since older books are
  often known only by the second. Otherwise, it needs the same title, an author with
  the same last name and the same initial, and the same language. This leaves out the
  studies about a book. Without an author, nothing is proposed if several authors
  used this title.
- Only printed texts are looked at: neither films, nor recordings, nor reviews.
- A collection of a publisher, such as "Folio", is not a series. In doubt, no series is
  proposed for a book. Comics get the first one that the record has.
- Their ISBNs are always given with 13 digits.

**The [Grand Comics Database](https://www.comics.org)** (GCD) describes comics of many countries,
with the role of each person. It is on by default, only for comics, through
[version 2 of its API](https://github.com/GrandComicsDatabase/gcd-django/wiki/API).

- A comic is looked for by its ISBN, with 13 then 10 digits; then by its series, its language and
  its number; then by the title of its story and one of its authors. The first sure match is taken.
  By number alone, a comic whose language is not known would be taken for a translation: nothing is
  then proposed. It is asked after the others, whose series and number help.
- It counts translators as writers, without telling. When a story has several writers, those that
  the original story does not have are taken for translators, if the GCD knows the original.
- Only facts are taken: neither summaries, nor notes, nor covers, whose rights are not the same or
  not clear.
- Its data are under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). Rayonne names
  it with a link to the record and to the licence next to its values, and keeps their origin. If you
  share records that hold them, such as a public catalogue, you have to name the GCD and the licence
  too, tell what you changed, and share this data under the same licence. Exports to Calibre do not
  have the origins.
- It accepts 30 requests an hour for an address without an account, and 2,000 a day with a token
  (December 2026). A comic takes three to six. The requests of the whole server are counted, one at
  a time, and a restart does not forget them. Automatic work leaves a third of them, or a tenth with
  a token, for people who ask about one comic: it completes about 120 comics a day without a token,
  and 450 with one. Then it waits, and goes on by itself. In the meantime, what the other sources
  say is written, and the comic is not said to be unknown.
- Answers are kept as those of Open Library. Once they are too old, they are only sent again if they
  have changed (`ETag`). When it answers `429`, it is left alone for as long as it asks.

To get a token, create an account on [comics.org](https://www.comics.org), then run this on your own
machine. Only give Rayonne the token, never the password:

```bash
read -rp 'User name: ' name && read -rsp 'Password: ' password && echo &&
  jq -n --arg username "$name" --arg password "$password" '$ARGS.named' |
  curl -sS https://www.comics.org/api/v2/auth/token/ -H 'Content-Type: application/json' --data @-
```

It is encrypted in the database, and never shown again.

In December 2026, the search was tried on the 20 known albums of
`backend/src/sources/known_comics.json`, in French, German, Spanish and English. It found 14 of them
with the right authors, 2 without their authors, and 4 not at all: two German series, a Spanish album,
and one that was looked for by the title of a chapter. Each new album takes several requests, so
without a token the limit of 30 an hour is soon reached: a large library needs one.

**The Zeitschriftendatenbank** (ZDB) and **Wikidata** are only for newspapers and magazines. Both are
on by default, and need no account.

- The ZDB describes the periodicals of the world that German and Austrian libraries have. It is asked
  through SRU, as the DNB, which publishes it. Its data are
  [under CC0](https://www.dnb.de/businessmodel.html).
- German libraries call weekly magazines newspapers: this is only believed of dailies.
- Wikidata tells how often a publication comes out, when no library does. Its data are
  [under CC0](https://www.wikidata.org/wiki/Wikidata:Licensing). It is asked through its Action API,
  since its query service announces changes for 2027.

**Google Books** needs an API key, created in the Google Cloud console. Its terms
[forbid permanent copies](https://developers.google.com/terms) of its content and
keeping its answers. Rayonne therefore asks again each time, and only proposes
facts, not descriptions or covers. The logo next to its results is
[required](https://developers.google.com/books/branding).

**Hardcover** was studied and left out for now (December 2026). Its API is in
beta: it can change, and tokens can be reset, without notice. It asks applications
never to have users paste a personal token, since such a token gives access to
their account. Doing it well means registering Rayonne with Hardcover and having
each user sign in there (OAuth). The data itself could be used: Hardcover claims
no rights over it, except that of its users, which public sites may not use.

**Other catalogues** can be connected with [source modules](source-modules.md), programs apart from
Rayonne that the administrator adds. They follow the same rules as the sources above, and take part in
automatic completion only if their terms and the administrator allow it.

To add a source to Rayonne itself, see `backend/src/sources/mod.rs`.

## AI provider

The AI is one more source, once the global administrator has set it up. A change
applies to the next request, without a restart.

- **Anthropic**: a key, and a model if the default does not suit.
- **OpenAI or compatible**: any server with the chat completions of OpenAI, such
  as OpenAI, Mistral, OpenRouter, or llama.cpp on your own machine. It needs the
  address of the API (up to `/v1`; that of OpenAI if empty), a model, and a key
  unless the server is yours and asks for none.

The model has to support structured outputs (answers that follow a JSON schema).
Use `https` for a server that is not on your own network: the key and the records
go through it.

Keys are encrypted in the database and never shown again. These variables are
used for the settings that the administrator leaves empty:

```
RAYONNE_AI_PROVIDER=anthropic        # or openai
RAYONNE_ANTHROPIC_API_KEY=
RAYONNE_ANTHROPIC_MODEL=claude-haiku-5-5
RAYONNE_OPENAI_URL=https://api.openai.com/v1
RAYONNE_OPENAI_API_KEY=
RAYONNE_OPENAI_MODEL=
```

The summary and the tags are written in the language that the user chooses: one
of the list, or that of each book. Their browser remembers the choice.

When a request fails, the user gets a short reason, and the log of the server has
the answer of the provider.
