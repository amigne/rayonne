# Display modes

| Mode     | What it is for                                                         |
| -------- | ---------------------------------------------------------------------- |
| List     | A table. Choose its columns, and sort with its headers                 |
| Grid     | Covers, in the size you like                                           |
| Shelves  | Spines, in the colour of the covers and as thick as the books are long |
| Carousel | One cover at a time, among its neighbours                              |

The mode, the sorting, the columns, the size of the covers and the inertia are kept for
each user on the server (`/me/display`), and found again on any device.

## Shelves

Leave the pointer on a book, or reach it with the Tab key: it comes off the shelf and
turns to show its cover, then goes back to its place the same way. A click opens it, or
chooses it while books are being chosen. On a touch screen, a tap opens the book. If the
system asks for reduced motion, the cover appears without moving.

The covers of the shelves on screen, then of those just around, are loaded in advance,
three at a time, once the page no longer scrolls. A book whose cover is not there yet
has it loaded before all others, and waits for it on the shelf. After one second, it
comes with a replacement cover, and the real one appears when it arrives. The last
covers are kept in memory, 400 at most and about 40 MB. Nothing is loaded in advance
on a touch screen.

## Carousel

|          |                                                                               |
| -------- | ----------------------------------------------------------------------------- |
| Keyboard | ← → one book, Page Up and Page Down ten books, Home and End, Enter to open    |
| Mouse    | Pull the covers, or throw them. Click one: it comes to the middle, then opens |
| Touch    | Swipe                                                                         |

Thrown covers go on at the speed of the mouse, slow down and stop with one in the
middle. A press stops them at once. **Inertia**, in the display options, sets how long
this lasts, from none to about four seconds.

Covers neither turn nor go on by themselves if the system asks for reduced motion.

## Colour and length

Both are computed by the background work (see `RAYONNE_WORKER` in
[search.md](search.md)), a few seconds after a book is added and once for each
file. The books that were there before are done after the update.

- **Colour:** the most present colour of the cover, where vivid colours count
  more than paper. The text of a spine is black or white, whichever has the
  better contrast, which is always at least 4.5:1.
- **Length:** the number of pages of PDF and comic files. For EPUBs it is
  estimated, with 1,500 characters a page, once their text has been extracted.
  PDFs need `poppler-utils`.

A book without a readable cover gets a plain colour of its own, and one without
a known length an average thickness. Thickness is adjusted a little for each
shelf to be filled: compare books of the same shelf.
