# Reading with an application

KOReader, Moon+ Reader and the other applications that know OPDS catalogues can browse
your libraries and take books from them.

1. Open the **Preferences**. Under **API tokens**, name the token, for example "E-reader".
   Leave **Reading application** as its use, then choose **Create**.
2. Copy the token: it is only shown once.
3. In the application, add an OPDS catalogue with:
   - the address shown under **Read with an app (OPDS)**;
   - any user name;
   - the token as password. That of your account is not accepted.

The application only offers the books that you have the right to download.

Create one token for each device. If you lose one, choose **Revoke** next to its
token: the others keep working.

## Choosing what a token allows

A token also lets a program use the API, described at `/api/docs` on your server. Only give
it what it needs:

- **Use** offers ready choices: **Read only**, **Reading application** and
  **Manage documents**. You can then tick or clear each right. **Delete for good** is never
  ticked for you.
- **Where**: clear **All my libraries, later ones too** to choose some of them.
- **End**: the token stops working by itself at that time. A message warns you a week before.

A token never allows more than what you can do yourself. **Reduce** takes rights away from a
token. To give more, create another one.

**Full access** marks a token made before these choices existed. Replace it with another.

Do not share your tokens: whoever has one can do all that it allows.
