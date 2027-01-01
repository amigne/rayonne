# Recommendations

"For you", above the books, suggests books that the user does not know yet, from
all their libraries. Each one comes with its reason: a book that they rated.

## What counts

- **Ratings** of the book: the overall rating counts twice as much as those of the
  writing and of the content. The quality of an ebook says nothing about the book,
  and is left out. So are ratings of books in the trash, or in a library that the
  user has lost.
- **4 and 5 stars** bring similar books; **1 and 2 stars** keep them away. With 3
  stars, a book says nothing.
- What links a book to one that the user rated: the **series**, the **author**, the
  **tags** (rare ones say more than common ones), and the **meaning** of its title,
  tags and description. The last one needs the vectors described in
  [search.md](search.md); without them, the others still work.

Tastes are not averaged: someone who likes cookbooks and space operas gets both,
rather than something in between. Suggestions are taken in turn from the different
interests and authors.

## What is left out

- Newspapers for those who liked no newspaper, and magazines for those who liked no
  magazine: having a subject in common is not enough.
- Books being read, read, rated or refused, and other copies of them: same title and
  same first author.
- All volumes of a series but one: the volume after the last one that the user
  knows, or else the first one.

## Refusing a book

The cross on a suggestion refuses it for good. The rest of its series is no longer
suggested either. "Undo" is offered right after; later, use
`DELETE /books/{id}/dismissal`.

Ratings and refusals are personal. They are not in the audit log, and no other user
sees suggestions based on them.

## Books that the libraries lack

Below, "Not in your libraries" suggests books to get. They have a faded cover, an
"Absent" label, and links to places that may have them.

The label is not stored, and nobody can edit it: Rayonne works out each time which
books are absent. A book stops being so as soon as a library that the user can open
has it. It is recognised by any of its ISBNs, or by its author and title, or by its
author, series and number. **When in doubt, it is taken for one that they have**, so
a few absent books are never suggested. It can still be wrong about a book without
an ISBN whose title is another translation: the cross refuses it.

Of a series, only the next volume is suggested. Authors, tags and the ratings of
the public count, but not the meaning of the texts, which are not known.

The global administrator chooses, in the administration screen:

- **The largest share** of absent books among all those suggested: 25 % at first.
  It is never exceeded, so with few other suggestions there may be none. With 0,
  sources are not asked.
- **The sites where they can be found**, under *Bookshops*. They serve for the books
  of the libraries too, on the page of each one, even when the share is 0.

### Links to bookshops

Kobo, amazon.fr, amazon.de and amazon.com are there at first. Any site can be added,
changed, turned off or removed. A site is the address of a search, with blanks:
`{query}`, `{title}`, `{author}` and `{isbn}`. The link is the first of these that can
be made:

1. on a site of Amazon, the page of the book, when it has the identifier of this site
   that Calibre keeps: `amazon` for amazon.com, `amazon_fr`, `amazon_uk` and so on for
   the others. Its form is checked: 10 letters or digits;
2. a search for the ISBN, which replaces `{query}` and `{isbn}`;
3. a search for the title and the first author. They replace `{query}`, and `{isbn}` too
   when it is the only blank and comes after a `?`. A site whose address has `{isbn}`
   elsewhere has no link for a book without an ISBN.

Sites in the language of the book come first. The others keep the order chosen by the
administrator. That of absent books is not known.

### What is sent

Books come from Open Library, if the administrator left it on (see
[metadata.md](metadata.md)). The server asks it, for each user who liked books, about
4 authors and 4 tags at most, each with a language:

    author:"Ursula K. Le Guin" language:fre
    subject:"science-fiction" language:fre

So it learns that someone on this server is interested in them. It does not learn
who, how they rated anything, or what the libraries have. Answers are kept for 30
days and shared by all users. Questions leave when a user opens their library, one
per second at most, and the page does not wait for the answers.

Covers come through the server. The sites where a book can be found get nothing
until someone follows a link; they then see that person's browser and the search,
but not the address of Rayonne.

Goodreads is not used: its API has been closed since December 2020.

## How close is close?

The similarity of two vectors depends on the model, so it is compared with that of
100 books of the libraries, by standard deviations above their mean. With 49 varied
books and voyage-4-nano, half of the pairs of the same genre were more than 1.7
above, and 95 % of the others below 1.2. With fewer than 20 books, the values
measured then are used.

## Speed

About one second for 50,000 generated books and a user with 1,000 ratings, on a
development machine. The page does not wait for it. The 200 strongest ratings count,
the latest first. Absent books add a few tenths of a second.
