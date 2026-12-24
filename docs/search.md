# Search

The search box of a library looks for:

1. Part of a **title, author or series**, even misspelt.
2. Words of the whole **description**, tags included.
3. Words **inside the book**, for EPUB and PDF files. They must all be in the same passage, except small ones such as "the".

Results come in that order. Quotes search for an exact phrase, and a minus sign excludes a word: `"nom de la rose" -film`.

## How it works

The server extracts the text of new and replaced files in the background, one at a time. The first start after an upgrade goes through all existing books. Progress can be read in the database: `book_formats.text_key` equals `object_key` once a file is done, and `text_error` tells why a file has no text.

- **EPUB** files are read by Rayonne. Files protected by DRM cannot be read.
- **PDF** files are read by `pdftotext`, from the `poppler-utils` package, in a separate process. The Docker image includes it. Elsewhere, install it; until then PDFs wait and the rest works. Scanned PDFs have no text to extract.
- **Comics** and other formats are left out.

The text is cut into passages of 2,000 characters at most. Each one keeps its position in `location`:

| Format | Location |
|---|---|
| PDF | `page`, from 1 |
| EPUB | `spine`, the position of the chapter from 0; `href`, its file; `offset`, the number of characters before the passage in the body of the chapter |

`offset` skips the characters that `\s` matches in JavaScript and the content of `script` and `style`, and counts code points. The position can thus be found again in a browser, whatever the layout.

Words are stemmed in the language of the book, then lose their accents, so `cheval` finds "chevaux" and `arreter` finds "arrêtèrent". The language comes from the metadata, or is detected from the text. No word is ignored when indexing, since the usual lists would drop "été" in French.

## Decisions

- **The extracted text is stored unencrypted in the database**, unlike the files. PostgreSQL cannot search encrypted text. Whoever can read the database can read the books, so protect it and its backups accordingly, for example with disk encryption.
- Only the first 20,000 matching passages are ranked in each language. For words found nearly everywhere, some books may be missing from the results.
- A search is stopped after 15 seconds.

## Size and speed

Measured with 40,000 books and 160,000 passages of generated text, on the development server:

| Search | Time |
|---|---|
| Rare word, or misspelt title | 10 to 50 ms |
| Word found in 4% of the books | 0.5 s |
| Word found in nearly all books | 1 s |
| Phrase made only of very common words | 3 s |

Passages took about 7 KB each, index included. Plan for 50 to 75 GB for a library of 10 million passages. Speed at that size has not been measured.
