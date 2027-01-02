# Rayonne

Rayonne is a web application that manages libraries of ebooks, for one reader or for
many, on your own server.

- **Libraries** shared between people, each with their role, and imported from or
  exported to Calibre.
- **Reading** of EPUB, PDF, Kindle files (AZW3, AZW, MOBI, PRC) and comics in the browser, with annotations, resuming where
  you stopped.
- **Search** in the records and inside the books, by words or by meaning.
- **Records** completed from public sources, with an AI if you want. What is not sure is marked, for a
  person to check.
- **Ratings** by criterion, reviews, and recommendations that say why.
- **Encrypted files**, on the local disk or in an S3-compatible bucket.
- **Reading applications**, through an OPDS catalogue and an API.

The interface is in French and in English.

## Documentation

- [Guides for users and administrators](docs/users/en/README.md)
- [Guides pour les utilisateurs et les administrateurs](docs/users/fr/README.md)

Rayonne runs with Docker Compose, on amd64 and arm64: start with
[Installing and configuring](docs/users/en/admin-installation.md).

These pages explain how the features work, and their limits:

| Subject | Page |
|---|---|
| Accounts, second factor, API tokens | [account-security.md](docs/account-security.md) |
| API for programs | [api.md](docs/api.md) |
| AI assistants (MCP) | [mcp.md](docs/mcp.md) |
| Adding books | [uploads.md](docs/uploads.md) |
| Calibre: import and export | [calibre.md](docs/calibre.md) |
| Browsing, filters and saved views | [browsing.md](docs/browsing.md) |
| Display modes | [display.md](docs/display.md) |
| Search | [search.md](docs/search.md) |
| Completing records | [metadata.md](docs/metadata.md) |
| Other catalogues, with source modules | [source-modules.md](docs/source-modules.md) |
| Recommendations | [recommendations.md](docs/recommendations.md) |
| Storage, encryption and recovery key | [encryption.md](docs/encryption.md) |
| Audit log | [audit.md](docs/audit.md) |
| Building the image, and releases | [deployment.md](docs/deployment.md) |

The server describes its API for programs at `/api/docs`. This page needs Internet access: your browser
gets what displays it from `cdn.redoc.ly`.

## Calibre libraries from Nextcloud and over WebDAV

Calibre libraries can be imported from Nextcloud, without giving Rayonne the password of
the account, and from other servers over WebDAV. Both need HTTPS. They go on in
the background, whatever their size: see [docs/calibre.md](docs/calibre.md), also for the
setting that allows servers of the local network.

## Calibre folder on the server

Importing from a folder of the server itself is disabled by default. To enable it, create a
dedicated folder and set `RAYONNE_CALIBRE_DIR` to its path:

- Imports cannot leave this folder. Paths are relative to it.
- With Docker, give the whole path of a folder of the server in `.env`, such as `/srv/calibre`.
  The user `rayonne` (10001) must be able to read it.

Any user can create a library, and can therefore import from this folder. Only
put in it what all users may read.

## Contributing

[AGENTS.md](AGENTS.md) explains how to build, test and change Rayonne: a Rust server
(Axum), a PostgreSQL database and a Svelte interface. [CHANGELOG.md](CHANGELOG.md)
lists the changes.

## License

AGPL-3.0-or-later, see [LICENSE](LICENSE).

What others wrote and Rayonne contains keeps its own licence. The link *Licences*, at the
bottom of each page, gives them all. In the image, they are in `/usr/share/doc`.
