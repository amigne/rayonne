# Adding and completing books

- [Adding files](#adding-files)
- [Importing a Calibre library](#importing-a-calibre-library)
- [Editing a record](#editing-a-record)
- [Choosing the type](#choosing-the-type)
- [The people of a comic](#the-people-of-a-comic)
- [Describing a newspaper or a magazine](#describing-a-newspaper-or-a-magazine)
- [Listing the articles of an issue](#listing-the-articles-of-an-issue)
- [New books completed by themselves](#new-books-completed-by-themselves)
- [Scanned documents](#scanned-documents)
- [Completing a record](#completing-a-record)
- [Completing several books](#completing-several-books)
- [Making names consistent](#making-names-consistent)

## Adding files

1. Open a library that you can write to, then choose **Add**.
2. Drop your EPUB, PDF, CBZ, CBR, AZW3, AZW, MOBI or PRC files, or choose **Choose files**.

It is quicker still to drop the files on a library in the bar on the left, or anywhere
among the books on screen. While you drag them, Rayonne tells where they would go. With
several libraries on screen, it asks **In which library?** and only offers those that you
can write to. The progress and the results appear at the bottom right.

The line of a file fills while it is sent, with the percentage. Then it says *Processing…* while the
server checks and stores the file, which can take a while for a large one.

Rayonne reads the title, the authors, the cover and the rest in each file. For each one,
you see:

- **Imported**: the book is in the library;
- **Duplicate**: the same file was already there;
- **Restored from the trash**: it was in the trash, and is back in its place;
- **Failed**: the reason is given.

Rayonne writes what it reads in one way: "HUGO, Victor (1802-1885)" becomes "Victor Hugo", and
"LE PETIT PRINCE (French Edition)" becomes "Le Petit Prince". When it is not sure, it leaves the
text as it is. What you write yourself is never changed.

### Smaller files

Soon after they are added, Rayonne makes EPUB and CBZ files smaller: it leaves out what is of no
use, such as files that the book never shows or copies of the same image, and compresses images
better, without any loss. The book stays the same, with your reading positions, highlights and
notes. Books that were added before an update of Rayonne are made smaller too, little by little.

Under **Formats**, the record of the book shows the present size of the file. A file that is
protected, signed or damaged stays as it is, and so do PDF, CBR and Kindle files. The original of a file
that was made smaller is not kept.

Some EPUB files hide other whole books. Rayonne takes them out: each one becomes a document of the
library, with the tag `SYSTEM:Embedded`, unless the library has it already. For the files that were
there before, start the cleaning yourself, as below.

Administrators of a library can do it again, for example after an update, and see what was
decided:

1. Choose **Clean the files**, in **Manage** for the whole library, after **Choose documents** for
   some of them, or on the record of a book for this one only.
2. To know first what would change, choose **Simulate**: nothing is touched, and the log says what the
   cleaning would do.
3. Start the cleaning. You can close the window: it goes on. **Stop the cleaning** leaves as they
   are the files that were not looked at yet.
4. The **Cleaning log** says, for each file, what was removed, merged or made smaller, and why the
   rest was not. **Kept or refused** only shows the latter, and **Books found in others** the hidden
   books, with a link to their page. **Download the log** saves it as text.

### Giving another file to a book

A book can have one file in each format. To add one, or to replace the one it has, open
the page of the book and drop the file on it, or choose **Add or replace a file** under
**Formats**.

Rayonne asks before it replaces a file: the current one is lost. The record does not
change. Reading positions, highlights and notes are kept, but may no longer match the
text.

## Importing a Calibre library

You need to be an administrator of the library.

1. Choose **Import**.
2. Choose where your library is:
   - **Nextcloud**: give its address, as in your browser, and the folder that holds
     `metadata.db`. **Sign in to Nextcloud** opens its page in another tab: sign in there
     and grant the access, within 20 minutes. Then come back to Rayonne, which goes on by
     itself and never sees your password.
   - **WebDAV**, for other file servers: give the address, your username, your password
     and the folder that holds `metadata.db`. Rayonne keeps this
     password, encrypted, until the import is over, then erases it. Prefer an app password, if
     your server offers them.
3. The analysis tells what the import would do, without writing anything. It lists the
   languages that do not exist, which the import leaves out.
4. **Confirm import** starts it. Books that are already there are left out: an import can
   be done again.

Calibre completes the year of a book with January 1. Such a date becomes the year alone: if the book
really came out that day, give it again in **Edit metadata**.

The import goes on in the server: you can close the page, or turn your computer off. The library
shows how far it is, and books appear there one by one. Elsewhere, a small button at the top of
the page reminds you of the import in progress, and leads to it.

- If the source no longer answers, the import waits and starts again by itself, for as long as it
  takes. **Try again now** saves waiting.
- If the source refuses the access, for instance because your password changed, choose
  **Give a new access**: the import goes on from where it was.
- **Stop the import** keeps the books that are already there. A new import adds the others.
- At the end, the files that could not be imported are listed, with the reason. **Try these files
  again** asks for them once more.

You can only have one import in progress at a time, and so can a library.

After an import from Nextcloud, or if you give up, Rayonne has its access deleted. If
Nextcloud does not confirm it, a message asks you to delete _Rayonne_ yourself, in the
personal settings of Nextcloud, under _Security_, _Devices & sessions_.

If the administrator of the server allows it, **Server path** reads a folder of the
server itself.

## Editing a record

**Edit metadata**, on the page of a book, changes everything in its record, cover
included. As you type, the authors, series and tags in use in the library are suggested.

Under **Cover**, choose among the images of the document: the one that the file names, its first page
or its first image. To get others:

- **Search the databases** asks for those of the sources that the administrator turned on;
- **Pick an image of this device** takes a file of your computer or your phone;
- **Address of an image** gets it from a public website. You can also drop an image in this
  frame.

Nothing changes before **Save**. A cover that you chose is never replaced by itself, and **Previous
cover**, on the page of the book, brings back the one before.

The date of a book or a comic, under **Published**, says what you know: a **Day**, a **Month and
year** or a **Year** alone. It is always shown as you gave it. Choose **Unknown** when nobody knows it:
Rayonne then shows none, and no longer looks for one.

**Languages** are chosen by their name, or by a code such as `fr`. A document can have several:
the first one is that of the search in its text. Only languages that exist can be added. An
older one marked as _unknown_ stays until you change the languages of the document: remove it then,
or replace it.

## Choosing the type

Each document is a **Book**, a **Comic**, a **Manga**, a **Newspaper** or a **Magazine**. A manga opens
from right to left, and is a comic for all the rest. A CBZ or CBR file is added as a comic, or as a manga
if it says so, and any other one as a book. To turn a whole series into manga, filter it and change the type
of all its volumes at once. A few minutes
later, Rayonne recognises newspapers and magazines among PDF and EPUB files, if the library
[completes its new documents](#new-books-completed-by-themselves).

- For one document, choose its **Type** in **Edit metadata**.
- For several, filter them or [choose them](browsing.md#choosing-several-books), then choose
  **Change the type** in **Manage** or in **Actions**.

Your choice stays when you add or replace a file, and nothing else in the record is lost: you
can change it back.

## The people of a comic

For a comic, **Edit metadata** has one field for each role: **Writing**, **Art**, **Inks**,
**Colours**, **Lettering**, **Cover art** and **Translation**. Each one takes several people,
shown in the order in which you add them, and the same person can be in several fields.

Rayonne fills them in when the CBZ or CBR file says who did what. The people of the comics that
were there before are under **Authors without a known role**: to give them one, remove them from
this field and add them to the right one.

Lists only name those who wrote or drew the comic, and those without a known role. The search and
the author filter find everyone.

## Describing a newspaper or a magazine

An issue has no author and no volume. **Edit metadata** asks for this instead:

- the **Name of the newspaper** or the **Name of the magazine**, the only one that is needed.
  Those of the library are suggested;
- the **Frequency**, to be given once: it applies to all the issues with the same name;
- the **ISSN of the publication (optional)**, printed next to the barcode or the publisher;
- the **Issue number**, which can be a text, such as `12-13` or `Special 5`;
- the date, under **Published**, in the form that suits the frequency: for instance a week and a
  year for a weekly, a month and a year for a monthly. It is always shown as you gave it;
- the **Edition**, such as `Lausanne` or `Evening`, to tell apart those of the same day;
- the **Title of the issue (optional)**, useful for a special issue. Without it, Rayonne shows the
  name, the date, the number and the edition.

When a book becomes a newspaper or a magazine, its series, or else its title, is proposed as the
name, and its volume as the number. Check them before you save. Its authors are no longer shown,
but come back if you make it a book again.

If you change the frequency, the dates that were already given stay.

## Listing the articles of an issue

On the page of a newspaper or a magazine, choose **Add articles**, or **Edit articles** if there
are some. For each one, give:

- its **Title**, the only thing that is needed;
- its **Authors**, who do not become authors of the issue;
- its **Section**, such as `Sport`;
- its **First page in the file**, which can differ from the number printed on the page. Choosing
  the article then opens the reader there.

**Move up** and **Move down** change their order. Everyone who sees the issue sees its articles, and
finds them by title or by author with the search.

## New books completed by themselves

After you add a book or a comic, Rayonne looks in public sources for what its file does not say, and
fills in the record. This takes a few minutes, or longer after a large import. What you write
yourself is never replaced, and an import from Calibre only gets what it lacks.

When Rayonne is not sure, for instance if two sources give different publishers, the book is marked
**To check**:

1. Choose **To check**, above the books, to see only these. The number is next to it.
2. Open one. Its page tells why, and shows the values that were found, with their source.
3. Keep the current value, choose another one, or write yours under **Another value**.
4. **Confirm**, or **Confirm and go to the next one**. The book is no longer marked.

To confirm many books as they are, choose **Confirm several documents** in **Manage**.

**Where the information comes from**, on the page of a book, tells the origin of each value and its
date. **Undo the completion** brings back the values from before, except what someone changed or
confirmed since.

A cover that is missing, blank or too small is looked for too. When none is found, Rayonne makes one
with the title and the authors. On the page of the book, **Previous cover** brings back the one
before.

If the administrator of the server has set up an AI, it chooses between the sources that disagree. It
cannot write a value of its own, except a summary and tags when no source has any. The origin of the
information tells what it chose, and between which values.

No source knows some books. **Let the AI describe the books that no source knows** allows it to write
their summary and their tags, if it says that it knows the book. Nothing can confirm what it writes:
these books are to check, and their page says that an AI wrote the description. This option is off at
first.

Administrators of a library find **Automatic completion** in **Manage**. There they can turn it off, do
without the AI, complete the books that were already there, follow the progress, stop it, and undo
what was done to all the books of an import.

### Newspapers and magazines

Rayonne also recognises issues of newspapers and magazines, puts them with the others of the same
name, and reads their number, date and edition in the name of the file and on its first page. A clear
name helps, such as `Le Monde 2026-12-26` or `Science n° 4123`.

An issue is marked **To check** when its name is new in the library, when its date was not
found, when its number and its date do not follow those of the others, or when the library already has
it. If a book only looks like an issue, it stays a book: choose its **Type** to say what it is.

The name of a new publication, or its ISSN, is sent to catalogues of periodicals. The next issues need
no request.

## Scanned documents

Some PDF and EPUB files are only images of pages. Rayonne recognises their text by itself, without
sending it anywhere, so that the search finds it. This takes a few seconds for each page. The file
stays as it is, and comics are left out.

The page of the book shows the progress. It also says that the text was recognised, since it may
contain mistakes: the search can miss a word. The language comes from the record, so give the right
one if the result is bad, then choose **Read these pages again**.

Pages that are bent, old or badly printed are read a second time by themselves, later and more
slowly. Rayonne keeps the better of the two texts of each page. Administrators of the library can ask
for this on any book with **Try a better reading**. The page of the book also tells how many pages
could not be read well.

To select or copy this text in another program, choose **PDF with text** on the page of the book, if
you may download it. It is another file, made in a moment, with the same pages: the original stays.
Documents that are signed or protected do not have it.

Administrators of a library find **Scanned documents** in **Manage**. There they can turn this off,
read the documents that were already there, stop, and see the problems. To choose some documents, use
**Choose documents** first.

## Completing a record

**Complete the record** looks for what is missing in public sources and, if the administrator
has set one up, with an AI.

1. Choose the sources, then **Search**.
2. Compare what they propose with the record. You can correct a value before taking it.
3. **Save the selection** only writes what you chose.

A value marked as coming from the AI alone is in no public source: an AI can be wrong,
above all about dates, publishers and ISBNs. The text of your books is never sent.

Public sources only know books and comics: here, only the AI is offered for newspapers and
magazines.

## Completing several books

**Complete**, in **Manage**, does the same search for all the books shown, or for those that
you picked with **Choose documents**.

1. Check the number of books and the estimated cost of the AI, then choose
   **Start**. You can close the page: the work goes on.
2. Later, **Review the proposals** shows you the books one by one.

Nothing is saved before your review.

## Making names consistent

**Harmonise**, in **Manage**, finds the authors, series, publishers and tags that are written
in several ways, such as "Jules Verne" and "Verne, Jules". Choose the name to keep, then
**Merge**. A merge cannot be undone.
