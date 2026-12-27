# Using your libraries from a program

A script, or a tool that someone made, can work with your libraries for you: add files with their
record, find a book by its ISBN, correct many records, or keep a list of your books up to date
elsewhere.

1. Open the **Preferences**. Under **API tokens**, name the token after the program.
2. Choose its **Use**: **Read only** to look for books, **Manage documents** to add and change them.
   Then clear what the program does not need.
3. Under **Where**, choose the libraries that it works with.
4. Choose **Create**, then give the program the token and the address of your server, followed by
   `/api/v1`.

The program acts in your name. It never does more than you can, and what it changes is in the audit
log of the library with the name of its token.

To stop it, choose **Revoke** next to its token.

## What to expect

- A program that deletes books moves them to the trash, where you can restore them. Only a token with
  **Delete for good** can go further, and only in the libraries that you administer. This right also
  lets it delete one of the files of a book, which does not go to the trash.
- A program that makes too many requests has to wait a little. The administrator chooses the limit.
- A program made for the first version of this API goes on working when the server is updated.

## Making one

The guide for those who write programs is
[in the documentation of the project](../../api.md), in English, with examples. Your server describes
all that is possible at `/api/docs`.
