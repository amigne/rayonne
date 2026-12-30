# Accounts and registration

- [Sending email](#sending-email)
- [Inviting](#inviting)
- [Opening registration](#opening-registration)
- [Managing accounts](#managing-accounts)
- [Audit log](#audit-log)

Everything is in the account menu, under **Administration**, in tabs.

![The administration page: its tabs on the left, and the invitation form](images/administration.png)

## Sending email

Invitations go through your mail server. Under **Email server**, give the host, the port,
the user name, the password and the sender. The password is encrypted, and never shown
again. **Delete the password** removes it, for a server that needs none.

The port decides how the connection is encrypted: from its start with 465, by STARTTLS with
the others, including 587, used if you give none.

Without a mail server, or if the email was not sent, pass on the link shown after each
invitation yourself.

## Inviting

Under **Invitations**, give the address of the person. You can open a library to them at
once, with a role, if you are its administrator. Choose **Invite**.

The link works once, for seven days. A new invitation to the same address replaces the
former one. Someone who already has an account does not need an invitation:
[share a library with them](libraries.md#sharing-it).

Under **Accounts**, **Waiting invitations** lists those that nobody has accepted yet, with their rights,
who made them and until when they are valid. To take one back, choose **Cancel**, then
**Cancel the invitation**: its link stops working at once.

**Global admin** lets someone manage the server: accounts, invitations and settings. It
gives no right on the libraries of others: only their administrators
[share them](libraries.md#sharing-it).

## Opening registration

At first, only people who are invited can create an account. Under **Registration**,
**Let anyone create an account** lets everyone who reaches the server register. They see no existing
library, but can create their own and upload files to them.

Addresses are not verified: someone can register with the address of another person. Before you
share a library with an address that you did not invite, ask the person whether the account is theirs.

If the server can be reached from the Internet, also turn on **Require a captcha (Cloudflare Turnstile)**, with the
two keys of a widget of your Cloudflare account.

## Managing accounts

Under **Accounts**, **Edit** changes the name, the address and the
rights of a person. You can also:

- **Create a password link**, for someone who forgot their password. First make sure that the
  request comes from them. The link goes by email if you have set a mail server; otherwise,
  pass it on yourself. It works once, for 24 hours, and a new one replaces it. You never know
  the password;
- **Deactivate**: the person can no longer sign in, and their API tokens are
  refused, but nothing is erased. **Activate again** gives them everything back. Until
  then, nobody can share or manage the libraries that they alone administer: the screen lists
  them, and asks first;
- **Delete account**: their annotations, ratings and other personal data are erased, and
  so are the libraries that nobody else administers. The screen lists these libraries and
  the people who will lose access to them. To keep one, ask its owner to give it another
  administrator first.

## Audit log

**Audit log** lists the sign-ins and the changes to accounts,
access, settings and books. It does not tell what people read, annotate or rate. Entries
are kept for a year.
