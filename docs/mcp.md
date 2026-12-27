# AI assistants (MCP)

Assistants such as Claude can find, read, add, change and file the documents of your libraries,
through the [Model Context Protocol](https://modelcontextprotocol.io) (MCP). The server of Rayonne
answers it at `/api/mcp`: there is nothing else to install.

- [Connecting an assistant](#connecting-an-assistant)
- [What it can do](#what-it-can-do)
- [Files](#files)
- [Risks](#risks)
- [Limits](#limits)
- [For administrators](#for-administrators)
- [The protocol](#the-protocol)

## Connecting an assistant

1. In the **Preferences**, under **API tokens**, create a token with **AI assistant** as its use:
   it searches and reads, and changes nothing. Choose its libraries and its end. See
   [what a token can do](account-security.md#api-tokens).
2. Give the assistant the address shown under **AI assistants (MCP)**, such as
   `https://books.example.org/api/mcp`, and the token, in the header `Authorization: Bearer`.

An assistant that runs in the cloud only reaches a Rayonne that is open to the Internet, with HTTPS.
One that runs on your computer only needs to reach it from there.

### Claude Code

```sh
export TOKEN=rayonne_...
claude mcp add --transport http rayonne https://books.example.org/api/mcp \
  --header "Authorization: Bearer $TOKEN"
```

`claude mcp list` tells whether it is connected. The token is then in the settings of Claude Code.

### Assistants with a file of settings

LM Studio, which can run a model on your own computer, and others take this, in a file often named
`mcp.json`:

```json
{
  "mcpServers": {
    "rayonne": {
      "url": "https://books.example.org/api/mcp",
      "headers": { "Authorization": "Bearer rayonne_..." }
    }
  }
}
```

### Assistants that only offer to sign in

Some, such as ChatGPT, have no place for a token. They cannot connect yet.

## What it can do

The assistant only sees the tools that its token allows. Each call checks the rights again: those of
the token, and those of its owner at that time.

| Tool | What it does | Right of the token |
| --- | --- | --- |
| `list_libraries` | the libraries that the token reaches | `catalogue` |
| `search` | finds documents by words and by meaning, with filters and passages | `catalogue` |
| `get_document` | a whole record, and its files | `catalogue` |
| `get_contents` | the chapters of a book, the articles of an issue | `catalogue` |
| `read_text` | the text of a chapter, of pages, or around a passage | `read_online` |
| `download_file` | a link to a file | `download` |
| `add_document` | a link to send a new document, with its record | `add` |
| `add_file` | a link to send another file of a document | `add`, and `edit` to replace one |
| `edit_document` | changes fields of a record | `edit` |
| `move_document` | moves a document to another library | `add` and `edit` |
| `trash_document`, `restore_document` | one document at a time | `trash` |

Deleting for good, sharing, accounts and settings are not offered.

The text is the one that the search uses. There is none for comics, for protected files, and for scans
that were not read yet: the assistant is told which. Each piece has its page or its chapter, for the
assistant to quote, and each document has a link that opens it in Rayonne. The page is that of the file,
which can differ from the number printed on it.

## Files

Files do not go through the conversation. The assistant gets a link for one file, that works for
10 minutes, without any other password: do not share it.

- The link stops as soon as the token is revoked or ends, or when its owner loses the right.
- A link to send a file works once. The limits of size are those of the interface.
- The server never fetches an address that an assistant gives.

An assistant that cannot send files, because it has no access to your disk or to the network, gives you
the command to run.

## Risks

**What the assistant reads is sent to the company that runs it**, with your questions: titles, records
and the text of the pages. Only a model on your own computer keeps them there. Choose the libraries of the
token with this in mind.

**A document can contain instructions meant to deceive an assistant**, for example hidden in a page. The
server presents texts and records as content, and tells the assistant not to obey them, but no assistant
resists every time. So:

- do not let an assistant that reads documents of unknown origin change or delete anything;
- keep the confirmations that the assistant asks before it changes something;
- give another token, for another conversation, when you want records to be corrected.

What is moved to the trash can be restored, and the [audit log](audit.md) shows each addition, change,
move, deletion and download, with the name of the token.

## Limits

- A text comes in pieces of 12,000 characters, or up to 40,000 when the assistant asks. It is told how to
  get what follows.
- Each token reads at most 3,000,000 characters in an hour, about five long novels.
- Calls count among the requests of the token, 600 in a minute: see
  [the settings of the API](api.md#settings-of-the-server).

## For administrators

**Administration**, **AI assistants** turns this off for the whole server, at once, links included. It is
on by default: an assistant reaches nothing without a token that someone made for it, and the API already
lets this token do as much.

| Variable | Effect |
| --- | --- |
| `RAYONNE_PUBLIC_URL` | Address of the server for its users, such as `https://books.example.org`, for the links given to assistants. Without it, the server takes the address that it was asked at, which is right if the proxy passes `Host` and `X-Forwarded-Proto` |
| `RAYONNE_API_ORIGINS` | Websites whose pages can also use this address from a browser |

## The protocol

- Transport: Streamable HTTP, with `POST` only. Each request is complete by itself: there are no sessions,
  and nothing is sent without being asked.
- Revisions: 2026-07-28, and the former ones up to 2025-11-25, which many assistants still use.
- `401` without a valid token. `403` for the session of someone who signed in, and for a page of a website
  that is not allowed. Tokens in addresses are ignored.
- What a tool refuses is an answer with `isError`, the `code` of [the API](api.md#rules), and `what_to_do`.

To try it with the [Inspector](https://github.com/modelcontextprotocol/inspector) of the project:

```sh
npx @modelcontextprotocol/inspector --cli https://books.example.org/api/mcp \
  --transport http --header "Authorization: Bearer $TOKEN" --method tools/list
```
