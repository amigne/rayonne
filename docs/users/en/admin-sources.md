# Metadata, AI and search by meaning

- [Public sources](#public-sources)
- [AI](#ai)
- [Search by meaning](#search-by-meaning)
- [Links to bookshops](#links-to-bookshops)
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

### Source modules

A module is a small program, next to Rayonne, that finds books in another catalogue.
[How to write or install one](../../source-modules.md).

1. Choose **Add a module** and give its address, with its key if it needs one.
2. **Test** shows its name and what it provides, or why it does not answer.
3. Choose whether to **Also complete new documents with it**. A module whose answers may not be
   kept is only asked by hand.
4. Choose **Save**. Its values have its name in the records.

Whoever runs a module answers for the right to use this catalogue. **Ask this module** turns it off
without removing it.

### Asking by themselves

Except Google Books, the public sources are also asked by themselves about each new document, unless the administrators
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

## Links to bookshops

Under **Bookshops**, choose the sites that **Find on…** offers on the page of a book. Kobo and
the sites of Amazon in French, in German and in English are there at first.

1. Under **Amazon site to add**, choose another country, then **Add**. For any other site, choose
   **Add another site** and give the address of its search.
2. **First for books in** gives the languages of a site: it then comes first for these books. The
   others keep the order of the list.
3. Turn off or remove the sites that nobody needs, then **Save**. Without any site, books have no
   such links.

A site is only contacted when someone follows a link. Rayonne reads nothing there.

## Suggestions of absent books

Under **Books outside the library**, choose the largest share of absent books among the suggestions.
Their links lead to the sites chosen under **Bookshops**. With 0, these suggestions are off.

[More about sources and AI](../../metadata.md) and [about search](../../search.md).
