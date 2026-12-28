# Using your libraries with an AI assistant

An assistant such as Claude can search your documents, read passages and answer with the page that it
quotes: “Which of my books talk about tides?”, “Sum up the third chapter”. If you let it, it can also add
documents or correct records.

## Before you start

- What the assistant reads is sent to the company that provides it. This means titles, records and the
  text of pages. Only a model that runs on your own computer keeps them with you.
- An online assistant can only reach servers that are open to the Internet.
- Connecting without a token needs [the public address of the server](admin-installation.md), given by the
  administrator.

## Connecting the assistant

1. Open the **Preferences**, then **AI assistants (MCP)** below the tokens, and copy the address.
2. In the settings of the assistant, add an MCP server, sometimes called a connector, with this address.
3. A page of Rayonne opens. Sign in if it asks you to.
4. Check the site that presents the assistant and the one that will get the answer. The name is not verified:
   only accept if you have just asked for this connection.
5. Choose the libraries, what the assistant can do and the end of the connection, then choose
   **Connect**.

At first, it searches and reads, and changes nothing. What is under **To give with care** is never ticked in
advance, even when the assistant asks for it.

The connection lasts as long as the assistant uses it at least once every 90 days, or until the end that you
chose. To stop it, choose **Disconnect** under **Connected assistants**, in the
**Preferences**. **Reduce** takes rights away from it. To give it others, connect it again, then
disconnect the former connection.

## Connecting it with a token

Some assistants ask for a token:

1. Open the **Preferences**. Under **API tokens**, name the token after the assistant.
2. Choose **AI assistant** as its **Use**: it searches and reads, and changes nothing.
3. Under **Where**, choose the libraries that it can read, then choose **Create**.
4. In the settings of the assistant, add an MCP server with this address and the token.
   [The detailed guide](../../mcp.md) gives the settings of several assistants.

To disconnect it, choose **Revoke** next to its token.

## Letting it act

When you connect it, or create the token, tick what else it can do: add, change, move to the trash, download. It never
does more than you can, and deletes nothing for good. What it changes is in the audit log of the library
with its name.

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
