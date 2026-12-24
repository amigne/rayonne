# Search

- [Search by words](#search-by-words)
- [Search by meaning](#search-by-meaning)

## Search by words

The search box of a library looks for:

1. Part of a **title, author or series**, even misspelt.
2. Words of the whole **description**, tags included.
3. Words **inside the book**, for EPUB and PDF files. They must all be in the same passage, except small ones such as "the".

Results come in that order. Quotes search for an exact phrase, and a minus sign excludes a word: `"nom de la rose" -film`.

### How it works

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

### Decisions

- **The extracted text is stored unencrypted in the database**, unlike the files. PostgreSQL cannot search encrypted text. Whoever can read the database can read the books, so protect it and its backups accordingly, for example with disk encryption.
- Only the first 20,000 matching passages are ranked in each language. For words found nearly everywhere, some books may be missing from the results.
- A search is stopped after 15 seconds.

### Size and speed

Measured with 40,000 books and 160,000 passages of generated text, on the development server:

| Search | Time |
|---|---|
| Rare word, or misspelt title | 10 to 50 ms |
| Word found in 4% of the books | 0.5 s |
| Word found in nearly all books | 1 s |
| Phrase made only of very common words | 3 s |

Passages took about 7 KB each, index included. Plan for 50 to 75 GB for a library of 10 million passages. Speed at that size has not been measured.

## Search by meaning

The "Semantic" button finds books by what they are about, whatever the words and even in another language: "un grand cétacé en mer" finds a passage about a whale. It compares vectors, lists of numbers that stand for the meaning of a text. There is one per book, from its title, authors, tags and description, and one per [passage](#how-it-works).

### Set up

Vectors are computed by a server of your own, so that the text of the books does not have to leave it. `docker-compose.yml` has everything: a `worker` that prepares the texts, and [llama.cpp](https://github.com/ggml-org/llama.cpp) with the open model [voyage-4-nano](https://huggingface.co/MongoDB/voyage-4-nano-GGUF). The model (374 MB) is downloaded at the first start.

| Variable | Use |
|---|---|
| `RAYONNE_EMBEDDINGS_URL` | Address of the embeddings server. Any server with an OpenAI-compatible `/v1/embeddings` works |
| `RAYONNE_EMBEDDINGS_MODEL` | Name of the model, `voyage-4-nano` by default |
| `RAYONNE_EMBEDDINGS_DIMENSIONS` | Size of the vectors: 256, 512, 1024 (default) or 2048 |
| `RAYONNE_EMBEDDINGS_PARALLEL` | Texts sent at the same time, 1 by default |
| `RAYONNE_WORKER` | `external` if `rayonne worker` runs on its own; otherwise the server does its work |

Give the same values to the server and to the worker. When the model or the size changes, all vectors are deleted at once and computed again, so they are never mixed.

**With an NVIDIA card**, use the image `ghcr.io/ggml-org/llama.cpp:server-cuda-b13642`, add `--n-gpu-layers 99` to its command and `gpus: all` to the service. Then raise `RAYONNE_EMBEDDINGS_PARALLEL`, for example to 8, with `--parallel 9` and `--ctx-size 36864` (4,096 per text). This has not been tested.

**With a Voyage key and no local server**, only the title, authors, tags and description of the books are sent to Voyage, never their text. If both are set up, the local server is used.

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
