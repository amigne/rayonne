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

- Books being read, read, rated or refused, and other copies of them: same title and
  same first author.
- All volumes of a series but one: the volume after the last one that the user
  knows, or else the first one.

## Refusing a book

The cross on a suggestion refuses it for good. The rest of its series is no longer
suggested either. "Undo" is offered right after; later, use
`DELETE /books/{id}/dismissal`.

Ratings and refusals are personal. They are not in the audit log, no other user
sees suggestions based on them, and nothing is sent to an external service.

## How close is close?

The similarity of two vectors depends on the model, so it is compared with that of
100 books of the libraries, by standard deviations above their mean. With 49 varied
books and voyage-4-nano, half of the pairs of the same genre were more than 1.7
above, and 95 % of the others below 1.2. With fewer than 20 books, the values
measured then are used.

## Speed

About one second for 50,000 generated books and a user with 1,000 ratings, on a
development machine. The page does not wait for it. The 200 strongest ratings count,
the latest first.
