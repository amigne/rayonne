# Reading with an application

KOReader, Moon+ Reader and the other applications that know OPDS catalogues can browse
your libraries and take books from them.

1. Open the **Preferences**. Under **API tokens**, name the token, for example "E-reader",
   then choose **Create**.
2. Copy the token: it is only shown once.
3. In the application, add an OPDS catalogue with:
   - the address shown under **Read with an app (OPDS)**;
   - any user name;
   - the token as password. That of your account is not accepted.

The application only offers the books that you have the right to download.

Create one token for each device. If you lose one, choose **Revoke** next to its
token: the others keep working.

A token gives the same access to your books as you have. Do not share it. It also lets a
program use the API, described at `/api/docs` on your server.
