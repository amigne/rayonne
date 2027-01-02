# Working on Rayonne

Rules and commands for everyone who changes this repository, human or not.

Rayonne is a multi-user web application that manages libraries of ebooks: a Rust
server, a PostgreSQL database and a Svelte interface, released as one Docker image.

## Layout

| Path | Content |
|---|---|
| `backend/` | Server and worker: Rust, Axum, `sqlx` |
| `backend/migrations/` | SQL migrations, applied when the server starts |
| `frontend/` | Web interface: Svelte, TypeScript, Vite |
| `docs/` | Documentation |
| `.github/` | CI workflows and the scripts they run |
| `Dockerfile`, `docker-compose*.yml` | Image and deployment |
| `docker/` | List of the images that only CI uses |
| `VERSION` | Version number of the whole project |

`backend/` and `frontend/` stay at the root of the repository: do not move them into
a `src/` folder.

The repository uses SHA-256 Git objects. Clone it with Git 2.42 or later. Every
GitHub Actions workflow needs `GIT_DEFAULT_HASH: sha256`, or its checkout fails.

## Setting up

Needed: [rustup](https://rustup.rs), which installs the version of Rust given by
`rust-toolchain.toml`; Node 22 with Corepack, which provides the version of pnpm
given by `frontend/package.json`; Docker; the tools of `poppler-utils`; `jpegtran`, from
`libjpeg-turbo-progs`; `qpdf`; `tesseract-ocr` with `tesseract-ocr-fra` and `tesseract-ocr-deu`;
`unzip`; and `curl`, `jq` and `python3-requests`, for the examples of the API.

Get the models that read difficult scans, 31 MB, which the tests need too:

```bash
.github/get-models.sh ~/.cache/rayonne-pp-ocr
export RAYONNE_PPOCR_DIR=~/.cache/rayonne-pp-ocr
```

Start a database for development and tests:

```bash
docker run -d --name rayonne-dev-db -e POSTGRES_PASSWORD=postgres \
  -p 127.0.0.1:5432:5432 pgvector/pgvector:pg19
export DATABASE_URL=postgres://postgres:postgres@localhost:5432/postgres
```

Run the server, on port 8080:

```bash
cd backend
export RAYONNE_MASTER_KEY=$(openssl rand -hex 32)   # keep it to reuse the data
RAYONNE_ADMIN_EMAIL=admin@example.org RAYONNE_ADMIN_PASSWORD=change-this-password cargo run
```

Run the interface, on port 5173, in another terminal:

```bash
cd frontend
corepack enable
pnpm install --frozen-lockfile
pnpm dev
```

`.env.example` lists the other settings.

## Checks

All of these must pass before a merge into `dev` or `master`, and CI runs them all there. For
work on a version, run those that your change [concerns](#what-ci-runs).

```bash
.github/check-version.sh

cd backend                      # with DATABASE_URL set as above
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo build --locked
cargo test --locked

cd ../frontend
pnpm run lint                   # `pnpm run format` lays the code out
pnpm run check
pnpm run test
pnpm run build
pnpm run test:e2e               # with DATABASE_URL too
```

Then the security checks, which look for advisories about dependencies, dangerous
code, secrets in the history, and mistakes in scripts, workflows and the Dockerfile:

```bash
cargo install --locked cargo-audit
.github/security-checks.sh      # or only `dependencies`, `code`, `secrets` or `scripts`
```

They fail on findings of medium severity or above. An exception needs the agreement
of the maintainer. It is written in the repository, next to its reason.

CI also builds the Docker image and starts it:

```bash
docker build -t ghcr.io/amigne/rayonne:smoke-test .
.github/smoke-test.sh smoke-test
.github/update-test.sh smoke-test   # from the last release, with data
```

To test the storage in S3 too, start a server for it. CI does; without the variable,
these tests are skipped.

```bash
docker run -d --name rayonne-dev-s3 -e ROOT_ACCESS_KEY=test-access \
  -e ROOT_SECRET_KEY=test-secret -e VGW_BACKEND=posix -e VGW_BACKEND_ARG=/tmp \
  -p 127.0.0.1:7070:7070 versity/versitygw:v1.12.0
export RAYONNE_TEST_S3=http://localhost:7070
```

Tests of the server create one database each on that of `DATABASE_URL`, and never
touch the others. Those of the interface are in `frontend/tests/`.

`pnpm run test:e2e` builds the server and the interface, then follows the main
journeys in a browser, in French, in English and on a small screen, and those of the
shelves, of dragged books and of reloaded pages in Firefox too. It needs its browsers once:
`pnpm exec playwright install --only-shell chromium firefox`. These tests are in
`frontend/e2e/`. They share one server with an empty database, so each one creates its
own accounts and libraries. When one fails, `pnpm exec playwright show-trace` opens the
trace kept in `frontend/test-results/`; CI keeps them as an artifact of the run.

### What CI runs

For `dev`, `master` and tags, everything. For a push to `issue/**`, a pull request to `dev-X.Y.Z`
and its merge, only what the changed files concern:

| Changed | Checks |
|---|---|
| Server | Server, interface, browser tests, image |
| Interface | Interface, browser tests, image |
| Tests of the interface | Interface, and browser tests for `frontend/e2e/` |
| Documentation | Interface, whose tests read the guides. Also the server for `docs/api*` and `docs/source-modules/` |
| Workflows, scripts, `Dockerfile`, lock files, anything else | Everything |

- A part is never checked halfway: all its tests run, as a change can break others. Browser tests
  are the exception: they only run in French, unless everything runs.
- What passed on a branch is not run again for its pull request, nor for its merge, if the files
  are the same. So open the pull request once the branch is checked, and bring the branch up to
  date with `dev-X.Y.Z` first if they changed the same parts.
- The image is only built from the pull request on. The security checks always run.

`.github/choose-checks.sh` decides, and `.github/choose-checks-test.sh` tests it: when a test
starts to read files of another part, change both. Tests are shared between several machines. To
run one of the shares of the server: `.github/test-server.sh 1/3`.

## Rules for the code

- Code, comments, commit messages, issues, pull requests and developer
  documentation are in English. The interface is in French and in English: add each
  text in both languages, in `frontend/src/lib/i18n.ts`.
- Each change comes with its tests and, when it changes what people see or do, with
  its documentation and an entry in `CHANGELOG.md` under *Unreleased*.
- `docs/users/` has the same pages in French and in English, changed together. Names of
  buttons are in bold, and are those of the interface: a test compares them.
  `pnpm run docs:images` makes their illustrations again, with the setup of the
  browser tests: run it when a screen that they show changes, and look at the result.
- Never change a migration that has been merged: `sqlx` stores its checksum, and
  servers refuse to start when it differs. Add a new one.
- Other programs count on the routes below `/api/v1`, described in `docs/api-v1.json`. What
  breaks them needs another version: a test refuses it. After any other change, run
  `RAYONNE_WRITE_API=1 cargo test the_contract_is_kept`, and commit that file. The other
  routes are only for the interface, and can change.
- Routes check the rights of the caller themselves. Test that others are refused.
- What the server refuses has a code, listed in `CODES` (`backend/src/error.rs`), and
  a message in English for programs and logs. The interface shows its own text,
  `rejected_<code>`, never the message. Do not rename a code after a release.
- Lock files are committed, and versions of tools are pinned: images by their digest, next to
  their tag, and actions by their commit.
- A package needs a licence listed in `frontend/notices.ts`, which writes the notices of the image from
  what it contains. When a package has no text of its licence, add it to `frontend/licenses/`. Add
  there what comes from elsewhere, such as a font or a model.

## Secrets

Never put a password, a token, a key or a `.env` file in the repository, an issue, a
pull request or a CI log. Tests generate their own values.

## Issues

Every change starts with an issue. It has at least these labels:

- `target:X.Y.Z`, the version that will contain it;
- `priority:critical`, `high`, `medium`, `low` or `information`.

It can also have `bug`, `security`, `enhancement`, `feature`, `epic`, and the parts
concerned, such as `frontend`, `backend`, `ci`, `docs` or `docker`. Issues with
`priority:information` wait for a decision of the maintainer.

**Never describe a vulnerability in a public issue, commit or pull request.** Report
it privately, with *Security → Report a vulnerability* on GitHub. It is fixed there,
and published once the fix is released.

## Branches and pull requests

- `master` holds releases, `dev` prepares the next one, and `dev-X.Y.Z` receives the
  work on version X.Y.Z.
- Work on a branch named `issue/<number>-<short-description>`, made from
  `dev-X.Y.Z`.

For each issue:

1. Make the change, and run the checks that it concerns.
2. Commit, push the branch, and wait for CI to pass.
3. Open a pull request to `dev-X.Y.Z`, and wait for CI to pass there too.
4. Merge it with a merge commit, then delete the branch.
5. Close the issue with a link to the pull request: GitHub only does it by itself
   for merges into `master`.

Never merge while CI is failing, never force-push, and never rewrite history that
was pushed.

Commit messages and titles of pull requests follow
[Conventional Commits](https://www.conventionalcommits.org/), with the number of the
issue: `feat: add login form (#12)`.

## Versions

`VERSION` decides the version number, which follows
[Semantic Versioning](https://semver.org). It has the suffix `-dev` until the
release. [docs/deployment.md](docs/deployment.md#releasing-maintainers) explains how
to change it and how a release is published. Only the maintainer decides to release.
