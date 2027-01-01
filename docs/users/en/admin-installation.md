# Installing and configuring

- [What you need](#what-you-need)
- [Installing](#installing)
- [Serving over HTTPS](#serving-over-https)
- [Settings](#settings)

## What you need

- A Linux server, amd64 or arm64, with Docker and Docker Compose.
- Room for the books, and about 2 GB for the images and the search model.
- A domain name and an HTTPS proxy, if the server can be reached from the Internet.

## Installing

1. Create a folder and download the Docker Compose file into it:

   ```bash
   mkdir rayonne && cd rayonne
   curl -fO https://raw.githubusercontent.com/amigne/rayonne/v0.0.2/docker-compose.yml
   ```

2. Create the configuration, with this version and a new master key:

   ```bash
   (umask 077; set -C; echo "RAYONNE_MASTER_KEY=$(openssl rand -hex 32)" > .env) &&
     echo "RAYONNE_VERSION=0.0.2" >> .env
   ```

3. Add your account to `.env`. Choose a password of at least 8 characters, and
   write it between the quotes:

   ```bash
   RAYONNE_ADMIN_EMAIL=you@example.org
   RAYONNE_ADMIN_PASSWORD=''
   ```

4. Start Rayonne:

   ```bash
   docker compose up -d
   ```

5. Open `http://localhost:8080` and sign in. Then remove these two lines from `.env`:
   they are only used to create the account. Run `docker compose up -d` again, so that the
   server forgets them.

**Keep a copy of `RAYONNE_MASTER_KEY` somewhere other than the server.** Without it, the
books cannot be read. Also create a [recovery key](admin-storage.md#creating-a-recovery-key)
before you add your books: without one, all your books are lost if the master key is lost.

## Serving over HTTPS

Rayonne answers over HTTP. Put a proxy that adds HTTPS in front of it. With
[Caddy](https://caddyserver.com), this configuration is enough:

```
books.example.org {
    reverse_proxy localhost:8080
    header Strict-Transport-Security "max-age=31536000"
}
```

If your proxy limits the size of uploads or the duration of responses, raise these
limits: a book sent from the browser can be 200 MB, and the export of a library can take long.

Rayonne sends its own security headers: the proxy must not replace them.

Then close port 8080 to other machines. A firewall is not enough, since Docker can go around it:
if the proxy is on the same server, add this to `.env`, then run `docker compose up -d` again.

```bash
RAYONNE_PORT=127.0.0.1:8080
```

## Settings

They are in `.env`, next to `docker-compose.yml`. After a change, run
`docker compose up -d` again. Put a value that has a `$`, such as a password, between single
quotes: Docker Compose would otherwise replace a part of it.

| Variable | Role |
|---|---|
| `RAYONNE_VERSION` | Version to run. Without it, the latest |
| `RAYONNE_PORT` | Port of the server, 8080 by default. With `127.0.0.1:` before it, only the server itself can use it |
| `RAYONNE_MASTER_KEY` | Key that protects the files. Required |
| `RAYONNE_RECOVERY_PUBLIC_KEY` | See [Storage and keys](admin-storage.md) |
| `RAYONNE_S3_…` | See [Storage and keys](admin-storage.md#using-s3-storage) |
| `RAYONNE_MAX_UPLOAD_BYTES` | Largest file sent from the browser, in bytes. 200 MB by default |
| `RAYONNE_CALIBRE_DIR` | Folder of the server that anyone can [import](../../../README.md#calibre-folder-on-the-server) from. None by default |
| `RAYONNE_AUDIT_RETENTION_DAYS` | How long the audit log is kept, 365 days by default |
| `RAYONNE_PUBLIC_URL` | Address of your server for its users, such as `https://books.example.org`. Needed for people to [connect an AI assistant](assistants.md) without a token. It must be in HTTPS |
| `RAYONNE_API_RATE` | Requests that each API token can make in a minute, 600 by default. 0 for no limit |
| `RAYONNE_API_ORIGINS` | Websites whose pages can use the API of your server, such as `https://tool.example.org`. None by default |
| `RAYONNE_WEBDAV_LOCAL_HOSTS` | File servers of the local network that imports may read, such as `nas.example.org`. Others must be reachable from the Internet |

The rest is set in the interface: account menu, then **Administration**. These changes apply at
once.
