# Jarida

Jarida is a newsletter platform, served as an HTTP API. Publishers create Newsletters and write
Issues; Subscribers sign up, confirm from their inbox, and receive each Issue by email.

- **Publishers** sign up, verify their Email Address and are reviewed by an Admin. Once verified,
  they Publish their own Newsletters and Send Issues, written in Markdown.
- **Subscribers** need no account. They Subscribe to a Published Newsletter, Confirm from a link in
  an email, and can Unsubscribe from any Issue, one-click (RFC 8058) included.
- **Owners and Admins** review and suspend Publishers, manage every Newsletter and remove
  Subscriptions.

Every email is recorded in the same database transaction as the change that made it owed (a
transactional outbox) and delivered afterwards by workers inside the server, so a request never
waits on, or fails because of, the email provider. Issue Emails have their own lane, so a large Send
does not hold up a confirmation email.

It is written in Rust with [actix-web](https://actix.rs), [sqlx](https://github.com/launchbadge/sqlx)
and Postgres. There is no frontend in this repository: the pages that links in emails open
(unsubscribe, verify email, accept an Invite) have to be built and hosted separately.

## Prerequisites

| Tool | Used for |
|---|---|
| Rust 1.97 or later ([rustup](https://rustup.rs)) | Building. CI and the Docker image use 1.97. |
| Docker with Compose v2 | Postgres 17, the local image store, and the integration tests. |
| GNU Make and Bash | The `make` targets. Run `make` on its own to list them. |
| A C compiler, `pkg-config` and the OpenSSL headers | Native dependencies. On Debian or Ubuntu: `sudo apt install build-essential pkg-config libssl-dev`. |
| `curl` and `jq` | Only for the walkthrough below. |

Ports 8900 (the API) and 5432 (Postgres) must be free.

## Getting started

```sh
git clone https://github.com/SanctumLabs/jarida.git
cd jarida

make create.envfile               # writes .env, which gives the build its DATABASE_URL
docker compose up -d --wait postgres
make tools.install.slqxcli        # once: installs sqlx-cli, which runs the migrations
make db.migrate.run
make run
```

Migrate before you build: sqlx checks every query against the database at compile time, so a build
against an empty one fails. To build with no database at all, set `SQLX_OFFLINE=true`.

The API is now on `http://127.0.0.1:8900`. In another terminal:

```sh
curl -i http://127.0.0.1:8900/liveness   # 200 while the server can reach the database
```

Then create the first Owner. It asks for a password of 12 to 128 characters:

```sh
make admin.create.owner EMAIL=owner@example.com
```

## Send your first Issue

Locally, emails are written to the server's log instead of being sent. An Issue Email must carry a
postal address, and an Owner's Newsletter takes it from the configuration, so stop the server and
start it with one:

```sh
APP_ISSUES__PLATFORM_POSTAL_ADDRESS="PO Box 1, Nairobi" make run
```

In another terminal, log in and Publish a Newsletter:

```sh
API=http://127.0.0.1:8900/api/v1
JSON='Content-Type: application/json'
printf 'Owner password: '; read -rs PASSWORD; echo

TOKEN=$(jq -n --arg p "$PASSWORD" '{email: "owner@example.com", password: $p}' |
  curl -s "$API/auth/login" -H "$JSON" -d @- | jq -r .data.access_token)
AUTH="Authorization: Bearer $TOKEN"

NEWSLETTER=$(curl -s "$API/admin/newsletters" -H "$AUTH" -H "$JSON" \
  -d '{"name": "Weekly Rust", "description": "Notes on the week"}' | jq -r .data.id)
curl -s -X POST "$API/admin/newsletters/$NEWSLETTER/publish" -H "$AUTH" | jq .data.status
```

Subscribe to it:

```sh
curl -s "$API/newsletters/$NEWSLETTER/subscriptions" -H "$JSON" \
  -d '{"name": "Ursula", "email": "ursula@example.com"}' | jq .data.status
```

About a second later the server logs a line with a `link` to `/api/v1/subscriptions/confirm?token=...`.
Open it (in a browser, or with `curl`) to Confirm the Subscription. Then write an Issue and Send it:

```sh
ISSUE=$(curl -s "$API/admin/newsletters/$NEWSLETTER/issues" -H "$AUTH" -H "$JSON" \
  -d '{"subject": "Hello", "body": "# Hello\n\nOur first Issue."}' | jq -r .data.id)
curl -s "$API/admin/newsletters/$NEWSLETTER/issues/$ISSUE/send" -H "$AUTH" -H "$JSON" \
  -d '{"version": 1}' | jq .data.status
```

A moment later, `GET .../issues/$ISSUE` answers `"status": "sent"` with an `audience_count` of 1, and
the server has logged the Issue Email.

**Publisher sign-up cannot be finished with logged emails.** Verification and Invite links set a
password, so the log deliberately leaves them out. To try those flows, send through
[Resend](https://resend.com), or a mock of it, by starting the server with all of
`APP_EMAIL__PROVIDER=resend`, `APP_EMAIL__RESEND__BASE_URL`, `APP_EMAIL__RESEND__API_KEY`,
`APP_EMAIL__RESEND__TIMEOUT_MILLISECONDS=10000` and `APP_EMAIL__SENDER`. Resend refuses a sender on a
domain you have not verified with it.

## Configuration

Settings are read in this order, each overriding the one before:

1. `configuration/base.yaml`
2. `configuration/<APP_ENVIRONMENT>.yaml`: `local` (the default), `docker` or `production`
3. environment variables starting with `APP_`, with `__` for nesting: `APP_DATABASE__PORT`

The server does not read `.env`. Only the build and the `make db.*` targets do, for `DATABASE_URL`;
export anything else.

`local` and `docker` carry development keys. `production` has none, and refuses to start until these
are set:

| Variable | Value |
|---|---|
| `APP_DATABASE__PASSWORD` | Password of the `jarida_app` role. Set `APP_DATABASE__HOST` too; TLS is required. |
| `APP_AUTH__SECRET_KEY` | Signs Access Tokens. At least 32 bytes. |
| `APP_AUTH__INVITE_URL` | `https` page where an invited Admin sets a password. |
| `APP_SUBSCRIPTIONS__UNSUBSCRIBE_SECRET_KEY` | Signs Unsubscribe links. At least 32 bytes. |
| `APP_SUBSCRIPTIONS__UNSUBSCRIBE_URL` | `https` page an Unsubscribe link opens. |
| `APP_PUBLISHERS__VERIFICATION_URL` | `https` page a Publisher's verification link opens. |
| `APP_OUTBOX__TOKEN_KEY` | Derives Invite and verification tokens. At least 32 bytes. |
| `APP_EMAIL__RESEND__API_KEY` | [Resend](https://resend.com) API key. |
| `APP_STORAGE__ACCESS_KEY_ID`, `APP_STORAGE__SECRET_ACCESS_KEY` | Credentials of the S3-compatible image store. |
| `APP_STORAGE__CDN_BASE_URL` | `https` address images are served from. |

Two more have placeholder defaults that start but do not work: `APP_APPLICATION__BASE_URL`, the
API's own `https` address, which confirmation and one-click Unsubscribe links start with, and
`APP_EMAIL__SENDER`, the `From` of every email. Set `APP_ISSUES__PLATFORM_POSTAL_ADDRESS` if Owners
or Admins will Send Issues from Newsletters of their own. The `admin` commands
need the same variables as the server. [The API reference](docs/api/README.md#configuration) covers
the settings in more detail.

## Development

| Command | What it does |
|---|---|
| `make test.unit` | Unit and doc tests. |
| `make test.integration` | Integration tests. Each starts its own Postgres container, so Docker must be running. |
| `make ci.check` | Most of what CI checks: format, Clippy with warnings as errors, all tests. CI also measures coverage and builds the Docker image. |
| `make db.migrate.add MIGRATION_NAME=<name>` | Adds a migration. |
| `make db.prepare` | Refreshes `.sqlx/` after a query changes. Commit the result. |
| `make db.shell` | Opens `psql` on the local database. |
| `make docker.up.d PROFILES=storage` | Starts Ministack, the local S3, for Newsletter Icons and Banners. |
| `make docker.down` | Stops the local containers and keeps their data. |
| `make docker.reset` | Stops them and **deletes** their data. |

To run the server itself in a container, with Postgres up and migrated as above, stop `make run` and
use `make docker.run`. It builds the image the first time; run `make docker.build` to rebuild it.

The server never migrates on start, so a deployment runs `sqlx migrate run` first, as the role that
owns the tables. The server connects as `jarida_app`, which must already exist and cannot change the
schema; [`init-db.sh`](scripts/database/postgres/init-db.sh) shows how to create it.

## Documentation

- [API reference](docs/api/README.md): every route, setting and admin command.
- [CONTEXT.md](CONTEXT.md): what each term means. Read it before naming anything.
- [AGENTS.md](AGENTS.md): architecture and conventions, for people and coding agents alike.
- [docs/](docs/README.md): everything else, including the design records.
