# Metadata proposed by AI

People who can edit a book can ask a language model to complete its record, with
"Complete with AI" on the page of the book. Nothing changes until they have
reviewed the proposals: each one is shown next to the current value, can be
corrected, and is saved only if it is ticked. What they accept is an ordinary
edit, and appears as such in the audit log.

| Field | Proposed |
| --- | --- |
| Summary | always; it replaces the current description if accepted |
| Tags | those to add |
| Series and number, publisher, date, language, ISBN | only when missing |

The summary and the tags are written in the language that the user chooses: one
of the list, or that of each book. Their browser remembers the choice.

Models make mistakes, above all about dates, publishers and ISBNs. Rayonne drops
what cannot be right, such as an ISBN with a wrong check digit, but cannot tell
whether the rest is true.

## What is sent

The title, authors, series, publisher, date, languages, tags, ISBN and
description of the book. Its text, its file, who asks, and what people read or
write about it are never sent. The dialog names the server that receives the
record.

## Provider

The global administrator chooses it in the administration screen. A change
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

When a request fails, the user gets a short reason, and the log of the server has
the answer of the provider.
