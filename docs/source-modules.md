# Source modules

Rayonne completes records from public sources, see [metadata.md](metadata.md). A source module
adds a catalogue that it does not know: a small program, apart from Rayonne, that gets a question
about a book over HTTP, and answers in JSON. It can be written in any language. It reaches neither
the database, nor the files, nor the keys of Rayonne, and a fault in it stops nothing else.

- [The contract](source-modules/openapi-v1.json), in the OpenAPI format, describes each field, its
  limits and its errors.
- [An example](source-modules/example.py) in Python, with invented books, needs nothing else. Copy it
  to write your own.

## Before you write one

Whoever runs a module answers for its right to use the catalogue: its licence, its terms, how often it
may be asked, and whether its answers may be kept. Rayonne cannot check that. Tell what they
say in what the module says of itself:

| Field | Effect |
|---|---|
| `may_be_kept` | With `false`, the module is only asked by hand, one document at a time. None of its answers is kept, except what someone chose to save. |
| `seconds_between_requests` | Time that Rayonne leaves between two requests, 60 seconds at most. |
| `attribution` | Shown next to what the module found, with its link. |

## What it answers

| Request | Answer |
|---|---|
| `GET /v1/source` | What the module is. Asked when it is added, then once a day. |
| `POST /v1/find` | The books that match a question, the best first, or an empty list. |
| `GET /v1/covers/{id}` | The image of a cover that it named. |

```bash
python3 docs/source-modules/example.py &
curl http://127.0.0.1:8090/v1/source
curl http://127.0.0.1:8090/v1/find -d '{"type": "book", "isbn": "9780000000019",
  "title": "", "authors": [], "series": null, "number": null, "language": null}'
```

- The question holds the type, ISBN, title, authors, series, number and language of the document, and
  nothing else: neither its text or its file, nor who asks, nor the name of the library.
- Answer `"matched_by": "isbn"` only for the edition that has the ISBN asked for. With `"title"`,
  Rayonne knows that it may be another edition, and is more careful with its publisher, date and ISBN. A
  result with the same title and only other authors is another book, and is left out.
- A book that is not known is an empty list, not an error.
- Dates can be partial: `2020`, `2020-05` or `2020-05-17`. Languages are ISO 639-3 codes, such as `fra`.
- Texts are plain text. The tags of HTML are taken out.
- Refuse a wrong key with 401. When there are too many requests, answer 429 with `Retry-After`. When the
  catalogue is out of order, answer 503: Rayonne asks again later.

Rayonne trusts nothing of an answer. A value that is too long is left out, and so is a result with a
value of the wrong type, such as a number in quotes. An answer of more than 1 MiB, that takes more than 15 seconds, or that redirects to another
address is refused. The other sources answer in the meantime.

Both sides ignore the fields that they do not know, so that version 1 can grow. A change that breaks
modules will have another version, and Rayonne says so when it does not know the version of a module.

## Checking it

Once the module runs, as [below](#running-it-next-to-rayonne), this command asks it about a book that does not exist, then about one that it knows, and names
each field that is wrong:

```bash
docker compose run --rm app rayonne check-module http://catalogue:8090 9780000000019
```

Give an ISBN, a title, or both: `check-module ADDRESS ISBN "TITLE"`. If the module needs a key, put it in
the variable `RAYONNE_MODULE_KEY`, and add `-e RAYONNE_MODULE_KEY` after `--rm`. It does not need the database: from the sources,
`cargo run -- check-module http://127.0.0.1:8090 9780000000019` works too.

## Running it next to Rayonne

With Docker Compose, in a file `docker-compose.override.yml` next to `docker-compose.yml`:

```yaml
services:
  app:
    networks: [default, modules]
  worker:
    networks: [default, modules]
  catalogue:
    networks: [modules]
    image: python:3-alpine # better with the digest of the version that you tried
    command: python3 /module.py
    environment:
      HOST: 0.0.0.0
      MODULE_KEY: ${CATALOGUE_KEY:?set it in .env}
    volumes:
      - ./example.py:/module.py:ro
    user: "65534"
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    restart: unless-stopped

networks:
  modules:
```

The module has a network of its own: on the one of Rayonne, it would reach the database. There are no `ports`: only the containers of Rayonne reach the module, not the public network. Its
address in Rayonne is then `http://catalogue:8090`. If it runs on another computer, use HTTPS and a key.

The global administrator adds it under *Metadata sources*, in the administration, with **Add a
module**. **Test** shows what it says of itself before it is saved. The key is encrypted like the others,
never shown again, and only sent to the address that it was given for.

A module takes no part in the automatic completion of new books until the administrator allows it.
Its answers then follow the same rules as those of the other sources. When it is removed, what it gave
to books stays, with its name.

Newspapers and magazines, and books that the libraries lack, are not asked about in this version.
