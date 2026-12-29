# Metadata, AI and search by meaning

- [Public sources](#public-sources)
- [AI](#ai)
- [Search by meaning](#search-by-meaning)
- [Suggestions of absent books](#suggestions-of-absent-books)

These settings are in the account menu, under **Administration**, in tabs. All are optional. Keys are
encrypted and never shown again.

## Public sources

Under **Metadata sources**:

- **Open Library** is on at first, without an account or a key;
- **Bibliothèque nationale de France**, **Deutsche Nationalbibliothek** and
  **Biblioteca Nacional de España** too: they know best the books in French, in German and
  in Spanish;
- **Grand Comics Database** too, for comics only, with the role of each person;
- **Zeitschriftendatenbank** and **Wikidata** too, for newspapers and magazines only;
- **Google Books** needs an API key, created in the Google Cloud console.

They receive the ISBN of a book, or its title, author and language, and for a comic its series and
number. For a newspaper or a magazine that is new in a library, they receive its ISSN, or its name and
its language.

The Grand Comics Database limits the requests: about 120 new comics a day are completed. With the
token of an account there, about 450 are. The others wait for their turn, and nothing has to be done.
[How to get a token](../../metadata.md#public-sources): never give the password. Its data are under a
licence, CC BY-SA 4.0, that asks to name it when you share them.

Except Google Books, they are also asked by themselves about each new document, unless the administrators
of its library turn off **Automatic completion**, in **Manage**. Without any source, nothing is asked.

## AI

An AI can summarise a book, propose tags and complete a record. It receives the record
and the most used tags of the library, never the text of the book. For an issue of a newspaper or a magazine, it also receives the
names of its files and their metadata.

1. Under **AI**, choose the provider: Anthropic, or any service compatible with
   OpenAI, including a server of your own.
2. Give the key, and the model if the one proposed does not suit you.
3. For a model whose price Rayonne does not know, give it: it is used to estimate the cost
   before each request about many books. Empty both fields to remove it.

Monthly limits, in tokens, cap the use of the AI for each user and for the whole server.
Once one is reached, requests stop until the next month.

Most providers charge for this service. Also set a spending limit in your account with
them.

## Search by meaning

The installation with Docker Compose includes it. The model, 374 MB, is downloaded at the
first start, and the text of the books does not leave your server.

An ordinary processor is enough for a few hundred books. Count a few minutes for each.
**Indexing**, in the **Manage** menu of a library, shows the progress.

Without this local server, a key under **Search by meaning** has Voyage do the computation.
It receives the records and what people search for, and the search is then limited to the
records.

## Suggestions of absent books

Under **Books outside the library**, choose the largest share of absent books among the suggestions,
and the sites where to look for them. With 0, these suggestions are off.

[More about sources and AI](../../metadata.md) and [about search](../../search.md).
