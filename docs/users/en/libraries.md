# Libraries and sharing

- [Creating a library](#creating-a-library)
- [Sharing it](#sharing-it)
- [Combining several libraries](#combining-several-libraries)
- [Moving a book to another library](#moving-a-book-to-another-library)
- [Hiding a library](#hiding-a-library)
- [The trash](#the-trash)

## Creating a library

In the bar on the left, choose **New library** and give it a name. You are its
administrator, and nobody else sees it until you share it, not even the administrators of
the server.

On a small screen, the button at the top left opens this bar.

## Sharing it

1. Open the library, then **Manage** and **Share**.
2. Give the email address of the person, who must already have an account.
   If anyone can register on your server, first ask the person whether the account is theirs:
   addresses are not verified.
3. Choose a role, and whether they can download the files.
4. Choose **Add**.

| Role | Allows to |
|---|---|
| **Read** | search and read the books, annotate and rate them |
| **Read/write** | also add and edit books, and move them to the trash |
| **Administrator** | also share, import, export and delete for good |

**Download** is a right of its own. Without it, people read in the browser but cannot
save the files.

The same screen changes a role or removes access. A library always keeps at least one
administrator.

**Audit log**, in **Manage**, shows who added, changed or deleted what. What people read,
annotate or rate is not in it.

## Combining several libraries

**All libraries** shows all your books together. To put only some of them together,
choose **Combine libraries…**. If you give this set a name, it becomes a catalogue and
stays in the bar on the left.

![The window that combines libraries, with the name of a catalogue](images/catalogue.png)

A catalogue is personal. The pencil next to its name changes or deletes it, which does
not touch the books.

## Moving a book to another library

With a mouse, drag the book from the list, the covers or the shelves, and drop it on a
library of the bar on the left. Those that accept it are outlined. With the keyboard or on a
touch screen, choose **Move to…** on the page of the book.

You need to be able to change the books of both libraries. Everything goes with the book: its
record, its files, the date when it was added, and everyone's annotations, ratings and
reading positions. Proposed information that was waiting for your review is discarded,
though.

To move several of them, [choose them](browsing.md#choosing-several-books) first. You can go on using
Rayonne during the move: a message tells how far it is. If some books cannot go, for instance because
the other library has them already, the others are moved, and the message names those that stay.

If some people cannot see the new library, Rayonne says how many will no longer see the book
and asks whether to go on. After the move, **Undo** puts it back where it was.

## Hiding a library

Do you share your screen, or can someone see your computer? A hidden library no longer appears
anywhere for you: neither in the bar on the left, nor in searches, nor in suggestions.

Open the library, then choose **Hide this library** in **Manage**. This is only for your account,
whatever your role. The other members see no difference.

To see it again:

1. In the menu of the account, choose **Show hidden libraries**.
2. Give your password. All your hidden libraries are shown, with a crossed-out eye.

They hide again after 5 minutes. **How long they are shown, in minutes**, in the **Preferences**,
changes this delay. A library that is open, or a book that you read, stays shown until you leave
it.

To hide them at once, press the F8 key, or choose **Hide now** at the top of the page. All the tabs
then go back to the start. Your place in the book is kept, but what you were writing or sending is
lost. On some laptops, F8 needs the Fn key too.

While a library is shown, **Stop hiding this library**, in **Manage**, makes it an ordinary one
again.

This is discretion on the screen, not encryption:

- the other members and the administrator of the server keep their access;
- someone who knows your password can show it;
- files that were saved on your device stay there.

Your API tokens, AI assistants and reading applications cannot give a password: they no longer
reach a hidden library, even if you chose it for them.

## The trash

**Move to trash**, on the page of a book, takes it out of the library without erasing
anything. **Trash**, in **Manage**, is where to find it again:

- **Restore** puts it back, with everyone's annotations and ratings;
- **Delete permanently** erases the book, its files, its annotations and its ratings. Only an
  administrator of the library can do it, and there is no way back.
