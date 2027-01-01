# Search

The search box looks for the words of the query and for its meaning at the same time. Results are grouped by book, with up to three excerpts. Click one to open the book at that place; the place where you were reading is kept until you turn a page.

- [Search by words](#search-by-words)
- [Search by meaning](#search-by-meaning)
- [How results are combined](#how-results-are-combined)

## Search by words

Rayonne looks for:

1. Part of a **title, author or series**, even misspelt. For a newspaper or a magazine: its name, number, edition and date, written `2026-03-12`, `12.03.2026`, `12 mars 2026` or `12 March 2026`, and the titles and authors of its articles. Those that match are shown with the result, up to three.
2. Words of the whole **description**, tags included.
3. Words **inside the book**, for EPUB, PDF and Kindle files. They must all be in the same passage, except small ones such as "the".

The search by words ranks them in that order. Quotes search for an exact phrase, and a minus sign excludes a word: `"nom de la rose" -film`. With quotes, only the words are searched, not the meaning.

### How it works

The server extracts the text of new and replaced files in the background, one at a time. The first start after an upgrade goes through all existing books. Progress can be read in the database: `book_formats.text_key` equals `object_key` once a file is done, and `text_error` tells why a file has no text.

- **EPUB** files are read by Rayonne, in a separate process with [limits](uploads.md), like the pictures of those that are scanned. Files protected by DRM cannot be read.
- **AZW3**, **AZW**, **MOBI** and **PRC** files are read from their [version for reading](uploads.md#files-for-kindle), an EPUB: what is said of EPUBs here applies to them.
- **PDF** files are read by `pdftotext`, from the `poppler-utils` package, in a separate process. The Docker image includes it. Elsewhere, install it; until then PDFs wait and the rest works. The pages that are only images are [read apart](#scanned-pages).
- **Comics** and other formats are left out.

The text is cut into passages of 2,000 characters at most. Each one keeps its position in `location`:

| Format | Location |
|---|---|
| PDF | `page`, from 1 |
| EPUB | `spine`, the position of the chapter from 0; `href`, its file; `offset`, the number of characters before the passage in the body of the chapter |

`offset` skips the characters that `\s` matches in JavaScript and the content of `script` and `style`, and counts code points. The position can thus be found again in a browser, whatever the layout.

Words are stemmed in the language of the book, then lose their accents, so `cheval` finds "chevaux" and `arreter` finds "arrêtèrent". The language comes from the metadata, or is detected from the text. No word is ignored when indexing, since the usual lists would drop "été" in French.

### Scanned pages

Pages that are only images are read by [Tesseract](https://github.com/tesseract-ocr/tesseract), on the server, once the rest of the text is there. The image is turned straight and its light evened out before. The file does not change. A page that Tesseract does not read well is [read again by PP-OCR](#difficult-pages).

- **Which pages.** In a PDF, those that an image covers, with little or no text, and those whose fonts do not say which letters they draw. In an EPUB, the large pictures of chapters without text. In a book that has text, a picture that does not look like paper is left out as an illustration. Documents of the type "Comic" are never read.
- **In which order.** New books before those that someone asked for. In each one, the first 12 and the last 4 pages first: the search for the ISBN and the completion of the record wait for these, for a day at most. The search finds the pages little by little. The vectors are computed at the end.
- **In which language.** Those of the record, three at most. Without any, the first pages tell it, and are read again if it is not English. If the language is not installed, the book waits and its page says so.
- **What is kept.** In `scan_pages`, for each page: the words with their position and confidence, the engine, its version and the language. The search takes the pages whose confidence is 50 or more, and marks their passages with `recognised`. A page is not read again after a restart, a cleaning of the file or a new indexing. It is given up after three tries, and the others go on.
- **An ISBN** that was only recognised is never sure: it is proposed.

Library administrators turn this off, start it for older books, stop it and follow it under "Scanned documents", in "Manage". Books that were there before this was possible are only read when someone asks for it.

Each page is read by a process of its own, with a low priority, one processor, 2 GB of memory and 2 minutes of processor time at most. `RAYONNE_OCR_PAGES` tells how many pages are read at once, 1 by default. Give it to the process that does the background work.

Measured with one processor: 2 to 7 seconds for a full page, 0.4 seconds more to prepare its image, and about 90 MB of memory. A word takes about 30 bytes in the database, so a book of 300 pages with 300 words each takes about 3 MB more.

**The Docker image** has French, English, German, Spanish and Italian. To add a language, build an image from it, here with Portuguese:

```dockerfile
FROM ghcr.io/amigne/rayonne:latest
USER root
RUN apt-get update && apt-get install -y --no-install-recommends tesseract-ocr-por
USER rayonne
```

Use it for `app` and `worker`. `apt-cache search tesseract-ocr-` lists the languages. The books that waited for one are then read by themselves. Outside Docker, install `tesseract-ocr` and its languages; without them, everything else works.

#### Difficult pages

[PP-OCR](https://github.com/PaddlePaddle/PaddleOCR) copes with paper that is bent, and with old or bad prints. It takes two to three times longer, so it only reads again the pages that need it, once no page waits for its first reading. The search has the text of Tesseract meanwhile.

- **Which pages.** Those that Tesseract read with a confidence below 85, whose lines are not straight, with more than 15 % of their letters outside the words that were found, or where most of the words do not exist. Library administrators can also ask for it, for one book or several. Comics never are.
- **Which text is kept.** One of the two for the whole page, never a mix. The better one has more letters in words of the language, from the lists that come with Tesseract. When both are within 5 %, as with old spellings, PP-OCR is kept if Tesseract hesitated (below 85) and it did not (95 or more). In doubt, the text of Tesseract stays.
- **Once for each version of the engine**, even if its text is not kept, and three tries at most. This goes on after a restart.
- **Pages that neither reads well**, where most of the words do not exist, are counted on the page of the book and under "Scanned documents".
- When a better text comes for the first or last pages of a book without ISBN, its number is looked for again. The sources are not asked again.

Nothing leaves the server, and nothing is downloaded while it runs. The image has the models PP-OCRv6 small, 31 MB, published by PaddlePaddle under the [Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0). The `Dockerfile` gives their addresses, versions and checksums, and the server refuses other files. They are run by [RTen](https://github.com/robertknight/rten), a library in Rust that is a part of the server. Outside Docker, get them with `.github/get-models.sh FOLDER` and set `RAYONNE_PPOCR_DIR` to this folder. Without them, or with `RAYONNE_PPOCR=off`, no page is read again and the rest works.

Each page is read by a process of its own, with a low priority, about 350 MB of memory, 4 GB of addresses and 20 minutes of processor time at most. `RAYONNE_PPOCR_THREADS` gives it more than one processor.

Share of wrong characters, with one processor. "Before" is Tesseract on the image as it is:

| Pages | Before | Tesseract | PP-OCR | Kept |
|---|---|---|---|---|
| Clean, two columns, or low resolution | 0.1 % | 0.1 % | 0.1 % | 0.1 % |
| Turned by 2° | 0.1 % | 0.1 % | 0.1 % | 0.1 % |
| Turned by 6° | 86 % | 0.1 % | 0.1 % | 0.1 % |
| Uneven light | 8.0 % | 0.1 % | 0.1 % | 0.1 % |
| Stained | 9.6 % | 0.5 % | 0.1 % | 0.5 % |
| Bent | 21 % | 21 % | 0.1 % | 0.1 % |
| Photograph of a bent page | 18 % | 16 % | 0.3 % | 2.9 % |
| Very worn print | 10 % | 10 % | 8.4 % | 10 % |
| Real scans, 1548 to 1994 | 8.5 % | 8.5 % | 6.6 % | 6.8 % |
| Seconds for each page | 2.8 | 3.2 | 7.0 | |

The first lines are 40 pages made for this, one in each of French, English, German and Spanish. The last one is 28 real pages: 12 in French, 6 in German, 6 in Spanish and 4 in English. No clean page was read again, and no page lost words that were right. The figures of real pages also count differences in the order of columns, and habits of those who typed them.

The real pages and their text come from data sets under the licence CC BY: [FoNDUE](https://github.com/FoNDUE-HTR) (`FONDUE-FR-PRINT-20`, `FONDUE-EN-PRINT-20`, `FONDUE-ES-PRINT-19`, `FONDUE-MLT-ART`), [Gallicorpora](https://github.com/Gallicorpora/HTR-imprime-18e-siecle), [Desenrollando el cordel](https://github.com/DesenrollandoElCordel/FoNDUE-Spanish-chapbooks-Dataset), and [Kovalewsky 1893](https://github.com/PSL-Chartes-HTR-Students/HN2021-Kovalewsky-1893) and [Expositions universelles](https://github.com/PSL-Chartes-HTR-Students/TNAH-2021-Expositions_Universelles) of the students of the École des chartes; and from [OCR-D](https://github.com/OCR-D/gt_structure_text), under CC BY-SA. To measure again, put pages in a folder as `fr-name.png` and run `RAYONNE_TEST_PAGES=folder cargo test --release measure_pages -- --ignored`: it writes what each engine read.

#### PDF with text

Whoever may download a scanned PDF can also get a version whose recognised text can be selected, copied and searched in any reader. The original never changes: this is another file, made when someone asks for it, then kept.

- **How.** [qpdf](https://qpdf.readthedocs.io), 11 or later, adds the words to the pages, without drawing them, with a font of 572 bytes that comes from Tesseract. Images are not compressed again. Pages that have a text of their own do not change.
- **What is checked.** The pages have the same sizes, look the same (four of them are compared, and one that has no new text) and give the new words. Otherwise, there is no such file.
- **What is refused.** A PDF that is signed, because its signature would be lost, or protected by encryption.
- **When the text changes**, after a second reading for example, the file is made again. It is deleted with the original, or when it is replaced.
- **What it takes.** About the size of the original. "Scanned documents" shows the number and the size of these files in the library. An export of the library has the originals, unless the box is ticked.

The Docker image has `qpdf`. Elsewhere, install it; without it, this version is not offered.

### Decisions

- **The extracted text, recognised or not, is stored unencrypted in the database**, unlike the files. PostgreSQL cannot search encrypted text. Whoever can read the database can read the books, so protect it and its backups accordingly, for example with disk encryption.
- Only the first 10,000 matching passages are ranked in each language. For words found nearly everywhere, some books may be missing from the results.
- A search is stopped after 15 seconds. It has 1,000 characters at most.
- At the same time, 6 searches run for everybody, and 2 for one person. Others wait for
  their turn, for 15 seconds at most.

### Size and speed

Measured with 40,000 books and 160,000 passages of generated text, on the development server:

| Search | Time |
|---|---|
| Rare word, or misspelt title | 0.1 to 0.5 s |
| Word found in many books | 0.5 to 0.6 s |
| Word found in nearly all books | 0.6 to 0.9 s |
| Phrase made only of the most common words | 1.7 s |

These times include the search by meaning among 40,000 passages. The first search for a word can take longer, up to 8 s for the last line, because the data has to be read from the disk. Searches of more than one second are reported in the log of the server with the time of each part, but without the query.

Passages took about 7 KB each, index included. Plan for 50 to 75 GB for a library of 10 million passages. Speed at that size has not been measured.

## Search by meaning

The search also finds books by what they are about, whatever the words and even in another language: "un grand cétacé en mer" finds a passage about a whale. It compares vectors, lists of numbers that stand for the meaning of a text. There is one per book, from its title, authors, tags and description, and one per [passage](#how-it-works).

### Set up

Vectors are computed by a server of your own, so that the text of the books does not have to leave it. `docker-compose.yml` has everything: a `worker` that prepares the texts, and [llama.cpp](https://github.com/ggml-org/llama.cpp) with the open model [voyage-4-nano](https://huggingface.co/MongoDB/voyage-4-nano-GGUF). The model (374 MB) is downloaded at the first start.

| Variable | Use |
|---|---|
| `RAYONNE_EMBEDDINGS_URL` | Address of the embeddings server. Any server with an OpenAI-compatible `/v1/embeddings` works |
| `RAYONNE_EMBEDDINGS_MODEL` | Name of the model, `voyage-4-nano` by default |
| `RAYONNE_EMBEDDINGS_DIMENSIONS` | Size of the vectors: 256, 512, 1024 (default) or 2048 |
| `RAYONNE_EMBEDDINGS_PARALLEL` | Texts sent at the same time, 1 by default |
| `RAYONNE_WORKER` | `external` if `rayonne worker` runs on its own; otherwise the server does its work |

With Docker, they are in `.env`, except `RAYONNE_WORKER`, which `docker-compose.yml` sets; an empty `RAYONNE_EMBEDDINGS_URL` lets Voyage compute the vectors, with `RAYONNE_VOYAGE_API_KEY`. Without Docker, give the same values to the server and to the worker. When the model or the size changes, all vectors are deleted at once and computed again, so they are never mixed.

**With an NVIDIA card**, use the image `ghcr.io/ggml-org/llama.cpp:server-cuda-b13642`, add `--n-gpu-layers 99` to its command and `gpus: all` to the service. Then raise `RAYONNE_EMBEDDINGS_PARALLEL`, for example to 8, with `--parallel 9` and `--ctx-size 36864` (4,096 per text). This has not been tested.

**With a Voyage key and no local server**, given in the administration page or in `RAYONNE_VOYAGE_API_KEY`, only the title, authors, tags and description of the books are sent to Voyage, never their text. Each search by meaning is sent there too. If both are set up, the local server is used.

### Indexing

New, changed and imported books are found by themselves. Books come first, then passages, starting with the latest books, so that results improve little by little. Library administrators follow the progress with the "Indexing" button, where they can also try failed files again or start from scratch. If the embeddings server stops, work resumes when it is back.

A passage that is too long for the model is represented by its beginning.

### Size and speed

Measured on 6 virtual cores of an Intel Haswell processor (2013), without a graphics card:

| | Result |
|---|---|
| Passages | 0.8 per second (370 tokens per second) |
| A 300-page book, about 300 passages | 6 minutes |
| One million passages | 15 days |
| Search | 0.1 s, or up to 1 s while indexing |
| Memory of the embeddings server | 550 MB |
| Vectors in the database | 5.5 KB per passage, index included |

**A processor like this one is enough for a few hundred books, not for tens of thousands**: 10 million passages would take about 5 months. Use a graphics card for these, or a remote machine that has one.

1024 dimensions take half the space of 2048. On a small test of 16 questions about 69 passages, they gave 89% of the same first ten results, against 76% with 512.

## How results are combined

1. Books whose title, authors or series contain the whole query come first.
2. The others are sorted by reciprocal rank fusion: each search gives a book `1 / (60 + rank)` points. A book found by both comes before a book found by one.

There is always a nearest text, even for a query about nothing in the library, so texts with a similarity below 0.30 are left out. In a test with 39 queries, this kept 17 of the 19 that had an answer and rejected 19 of the 20 that had none. The limit is only valid for voyage-4-nano.

If the search by meaning does not answer within 3 seconds, the results by words are shown alone, with a message.
