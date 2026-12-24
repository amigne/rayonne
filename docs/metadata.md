# Completing the record of a book

People who can edit a book can look for what its record lacks, with "Complete the
record" on the page of the book. Nothing changes until they have reviewed what was
found: the current value and those of each source are shown side by side, with a
link to where they come from. What is chosen can be corrected, and only that is
saved, as an ordinary edit that appears as such in the audit log.

| Field | Open Library | Google Books | AI |
| --- | --- | --- | --- |
| Cover | yes | no | no |
| Description | yes | no | written for the occasion |
| Tags to add | yes | yes | yes |
| Series and number | yes | no | yes |
| Publisher, date, language, ISBN | yes | yes | yes |

A value that several sources agree on is shown once, with all of them. One that
only the AI gives is marked as such. Models make mistakes, above all about dates,
publishers and ISBNs.

A public source is asked by ISBN, then by title and author if it does not know
it. In the second case it can be another edition, so only missing fields are
filled in. The dialog names the book that was found.

Each source is asked separately: one that is out of order does not block the
others.

## What is sent

- To public sources: the ISBN, or the title, the first author and the language.
- To the AI: the title, authors, series, publisher, date, languages, tags, ISBN
  and description.

The text of the book, its file, who asks, and what people read or write about it
are never sent. Requests come from the server, including those for covers, so
sources do not see the addresses of users. The dialog names the servers.

## Public sources

The global administrator chooses them in the administration screen, or with these
variables:

```
RAYONNE_GOOGLE_BOOKS_KEY=
```

**Open Library** (Internet Archive) is on by default and needs no account. As it
asks, Rayonne says its name, sends one request per second at most for the whole
server, stops for a while when told to, and keeps the answers: 30 days, or 2 days
for a book that was not found. The kept answers do not tell who asked.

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

To add a source, see `backend/src/sources/mod.rs`.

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
