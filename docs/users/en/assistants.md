# Using your libraries with an AI assistant

An assistant such as Claude can search your documents, read passages and answer with the page that it
quotes: “Which of my books talk about tides?”, “Sum up the third chapter”. If you let it, it can also add
documents or correct records.

## Before you start

- What the assistant reads is sent to the company that provides it. This means titles, records and the
  text of pages. Only a model that runs on your own computer keeps them with you.
- An online assistant can only reach servers that are open to the Internet.
- Some assistants, such as ChatGPT, have no place for a token: they cannot connect
  yet.

## Connecting the assistant

1. Open the **Preferences**. Under **API tokens**, name the token after the assistant.
2. Choose **AI assistant** as its **Use**: it searches and reads, and changes nothing.
3. Under **Where**, choose the libraries that it can read, then choose **Create**.
4. Open **AI assistants (MCP)**, further down, and copy the address.
5. In the settings of the assistant, add an MCP server with this address and the token.
   [The detailed guide](../../mcp.md) gives the settings of several assistants.

To disconnect it, choose **Revoke** next to its token.

## Letting it act

When you create the token, tick what else it can do: add, change, move to the trash, download. It never
does more than you can, and deletes nothing for good. What it changes is in the audit log of the library
with the name of its token.

To add or download a file, the assistant gets a link that works for 10 minutes. Do not share it: it is
enough to reach the file.

## Staying careful

A document can contain hidden instructions, made to deceive an assistant. Rayonne tells it not to follow
them, but no assistant resists every time:

- do not give the right to change or delete to an assistant that reads documents of unknown origin;
- read what the assistant asks you to confirm.

## If it does not find a text

Comics and protected files have no text to read. The server first has to read a document that was just
added, or a scan: try again later.
