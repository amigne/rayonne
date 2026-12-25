# Adding and completing books

- [Adding files](#adding-files)
- [Importing a Calibre library](#importing-a-calibre-library)
- [Editing a record](#editing-a-record)
- [Completing a record](#completing-a-record)
- [Completing several books](#completing-several-books)
- [Making names consistent](#making-names-consistent)

## Adding files

1. Open a library that you can write to, then choose **Add**.
2. Drop your EPUB, PDF, CBZ or CBR files, or choose **Choose files**.

It is quicker still to drop the files on a library in the bar on the left, or anywhere
among the books on screen. While you drag them, Rayonne tells where they would go. With
several libraries on screen, it asks **In which library?** and only offers those that you
can write to. The progress and the results appear at the bottom right.

Rayonne reads the title, the authors, the cover and the rest in each file. For each one,
you see:

- **Imported**: the book is in the library;
- **Duplicate**: the same file was already there;
- **Restored from the trash**: it was in the trash, and is back in its place;
- **Failed**: the reason is given.

## Importing a Calibre library

You need to be an administrator of the library.

1. Choose **Import**.
2. Give the WebDAV address of your file server, such as Nextcloud, and the folder that
   holds `metadata.db`. Your password is not stored. Prefer an application password.
3. **Analyze** tells what the import would do, without writing anything.
4. **Confirm import** starts it. Books that are already there are left out: an import can
   be done again.

If the administrator of the server allows it, **Server path** reads a folder of the
server itself.

## Editing a record

**Edit metadata**, on the page of a book, changes everything in its record, cover
included. As you type, the authors, series and tags in use in the library are suggested.

## Completing a record

**Complete the record** looks for what is missing in public sources and, if the administrator
has set one up, with an AI.

1. Choose the sources, then **Search**.
2. Compare what they propose with the record. You can correct a value before taking it.
3. **Save the selection** only writes what you chose.

A value marked as coming from the AI alone is in no public source: an AI can be wrong,
above all about dates, publishers and ISBNs. The text of your books is never sent.

## Completing several books

**Complete**, in **Manage**, does the same search for all the books shown, or for those that
you picked with **Choose books**.

1. Check the number of books and the estimated cost of the AI, then choose
   **Start**. You can close the page: the work goes on.
2. Later, **Review the proposals** shows you the books one by one.

Nothing is saved before your review.

## Making names consistent

**Harmonise**, in **Manage**, finds the authors, series, publishers and tags that are written
in several ways, such as "Jules Verne" and "Verne, Jules". Choose the name to keep, then
**Merge**. A merge cannot be undone.
