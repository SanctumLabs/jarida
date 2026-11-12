# Admin authentication, authorization and audit trail: design

## Intent

Jarida is moving from one Newsletter to many. Admins will create Newsletters through a protected endpoint, and later they will Remove Subscriptions. Both need to know who is acting and whether they may do it, and every Admin action should be traceable from the first migration, because an audit trail added afterwards has gaps.

This is the first of four projects, in this order:

1. **Admin authentication, authorization and audit trail** (this document).
2. **Newsletters**: many Newsletters, Admin creates them, Subscriptions belong to one.
3. **Unsubscribe and Removal**: ending a Subscription.
4. **Subscriber accounts**: Subscribers who log in (name changes, and anything else that needs a known Subscriber).

Decisions already made for projects 2 to 4 are recorded at the end so they are not lost. They are not part of this build.

There is no traffic and there are no real users yet, so breaking changes are acceptable. Migrations must still carry existing rows forward (AGENTS.md).

## Goals

- An Admin logs in with email and password and gets a short-lived access token (JWT) and a refresh token.
- The data model keeps an Account separate from its Credentials, so OAuth2 can be added later as another Credential kind without reshaping tables.
- Two roles: **Owner** (manages Admins) and **Admin** (everything else that later projects add). The Owner is the only one who can invite or remove Admins.
- The Owner invites an Admin by email. The Admin sets their own password through the invite link.
- The first Owner of a fresh deployment is created by a CLI subcommand of the `jarida` binary, which also resets a forgotten password.
- Removing an Admin takes effect on their next request.
- Every Admin action writes an **Audit Event** (who, what, which resource, when) in the same transaction as the change.
- Database triggers on selected tables write **Change Records** for every `INSERT`, `UPDATE` and `DELETE`, excluding secret and personal columns, so changes made behind the application's back (a manual SQL statement, a script) are visible. Audit Events and Change Records carry the Postgres transaction id, so a Change Record with no matching Audit Event is a change the application did not make.
- Login works the same whether the client is a script today or a browser frontend later.
- The application connects to Postgres as a restricted runtime role that cannot change, delete or forge audit records, or alter the triggers. Migrations run as the role that owns the tables.

## Non-goals

- Any frontend. The API is used directly (curl, scripts, an HTTP client).
- Subscriber accounts or Subscriber login (project 4).
- OAuth2 login. The model leaves room for it; nothing is built.
- Password reset by email. A forgotten password is reset with the CLI.
- More than one Owner through the API, or promoting an Admin to Owner. The schema does not forbid a second Owner; there is just no operation for it.
- An API for reading the audit trail. The Owner queries it with SQL for now.
- The outbox relay for email. Invites send email the way Subscribe does today; see "Email" below.
- Refresh tokens in cookies. See "Browser later".
- Newsletter endpoints (project 2). After this project an Admin can log in and see themselves, and nothing more.

## Anti-goals (a failure even if it works)

- A password, password hash, refresh token, invite token or JWT appears in logs, `Debug` output, error messages, Audit Events or Change Records.
- A removed Admin can still act, or can mint new access tokens.
- An Admin who is not the Owner can invite, remove or otherwise manage Admins.
- A change to an audited table made through the application has no Audit Event in the same transaction. That breaks the "unmatched Change Record means out-of-band change" rule.
- The login endpoint lets a caller tell "no such account" apart from "wrong password", by response or by timing.
- Production starts with a default signing secret.
- Invite tokens behave like Confirmation Tokens (reusable, never expiring, stored in plaintext).
- The `domain` modules depend on actix, sqlx, a JWT library or an argon2 library (AGENTS.md dependency direction). Hashing and token signing sit behind ports.

## Constraints

Everything in AGENTS.md applies: domain/inbound/outbound/infra/app layering, ports in `domain/<context>/ports`, value objects that are always valid, one error enum per operation, `ApiV1::scope` gets each new service as another argument, `query!` with committed `.sqlx/`, new migrations only, Conventional Commits, `CONTEXT.md` updated in the same change.

Postgres is 17 (`compose.yaml`). The integration tests use `testcontainers_modules::postgres::Postgres::default()`, whose default image tag may be older than 13; `pg_current_xact_id()` needs 13+, so pin the test image to `17-alpine` to match.

`compose.yaml` also defines a CockroachDB cluster. CockroachDB does not support `xid8`, `pg_current_xact_id()` or this trigger design. The app is built for Postgres; running on CockroachDB is not a goal of this project.

`scripts/database/postgres/init-db.sh` does not parse today (a curly quote on line 25 leaves a string open, so `bash -n` fails and a fresh compose volume never initialises). It is fixed here, because the runtime role is created there.

## Domain language

These terms are new. They belong to a new bounded context (suggested name `access`, under `src/lib/domain/access/`), with its own section in `CONTEXT.md` or a `CONTEXT.md` per context, as the builder prefers. Audit Events are shared by every context that changes something on an Admin's behalf.

- **Account**: someone who can log in to the API. It has an email address, a role and an Account Status. Avoid: user, login, member.
- **Owner**: the role that manages Admins. There is always at least one Owner.
- **Admin**: the role for people who run the Newsletters. An Owner can do everything an Admin can. Update the existing `CONTEXT.md` definition: an Admin runs the Newsletters (plural) and is now an Account. "Admin" in prose still means anyone with Admin permissions, Owners included.
- **Account Status**: **Invited** (an Invite was sent and no password is set yet), **Active** (may log in), **Removed** (an Owner removed them; may not log in). Only Active Accounts can log in or act.
- **Credential**: how an Account proves who it is. Only the password kind exists now. OAuth is a later kind.
- **Invite**: the Owner's offer to make someone an Admin, delivered by email. It carries an Invite Token.
- **Invite Token**: the secret in an Invite. Used once, expires, stored hashed, revoked when superseded.
- **Session**: one login. It lasts as long as its chain of refresh tokens. Logging out ends a Session.
- **Actor**: who performed an action: an Account, or the CLI.
- **Audit Event**: the application's record that an Actor did something to a resource at a time.
- **Change Record**: the database's record that a row in an audited table was inserted, updated or deleted, whoever did it.

## Data model

Table names are suggestions; the shape is the decision.

### `accounts`

- `id uuid` PK
- `email text NOT NULL UNIQUE`: same normalisation and validation as `EmailAddress` (see "Left to the builder" on sharing the type).
- `role text NOT NULL CHECK (role IN ('owner','admin'))`
- `status text NOT NULL CHECK (status IN ('invited','active','removed'))`
- `created_at`, `updated_at`

At least one Active Owner must exist after the first one is created. Enforce it in the domain service, with the Owner rows locked (`FOR UPDATE`) in the same transaction as any change that could break it. A database trigger is not needed for this.

### `credentials`

- `id uuid` PK
- `account_id uuid NOT NULL REFERENCES accounts(id)`
- `kind text NOT NULL CHECK (kind IN ('password'))`: OAuth later adds `'oauth'` with `provider` and `subject` columns, and a unique index on `(provider, subject)`.
- `password_hash text NULL`: argon2id PHC string, required when `kind = 'password'` (CHECK).
- `created_at`, `updated_at`
- Unique `(account_id) WHERE kind = 'password'`: at most one password per Account.

### `invites`

- `id uuid` PK
- `account_id uuid NOT NULL REFERENCES accounts(id)`
- `token_hash text NOT NULL UNIQUE`: SHA-256 of the token. The token is 256 random bits, so a fast hash is enough; argon2 is for passwords.
- `invited_by uuid NOT NULL REFERENCES accounts(id)`
- `created_at`, `expires_at`
- `used_at NULL`, `revoked_at NULL`

An Invite is usable when it is neither used nor revoked and `now < expires_at`. At most one usable Invite per Account: issuing a new one revokes the old one in the same transaction.

### `refresh_tokens`

- `id uuid` PK
- `session_id uuid NOT NULL`: every token in one Session's rotation chain shares it.
- `account_id uuid NOT NULL REFERENCES accounts(id)`
- `token_hash text NOT NULL UNIQUE`: SHA-256 of a 256-bit opaque token.
- `created_at`, `expires_at`
- `replaced_at NULL`: set when it was rotated.
- `revoked_at NULL`

Not audited by triggers (high churn, like `subscription_tokens`).

### `login_attempts`

- `id`, `email text`, `attempted_at`, `succeeded bool`

Feeds the login rate limit, the same rolling-window idea as the Confirmation Request Limit. Not audited by triggers.

### `audit_events`

- `id uuid` PK
- `occurred_at timestamptz NOT NULL`
- `actor_kind text NOT NULL CHECK (actor_kind IN ('account','cli'))`
- `actor_account_id uuid NULL REFERENCES accounts(id)`: set when `actor_kind = 'account'`.
- `actor_detail text NULL`: for the CLI, the OS user that ran it.
- `action text NOT NULL`: dotted names, for example `account.invited`, `account.invite_revoked`, `account.activated`, `account.removed`, `account.password_reset`, `account.owner_created`, `session.started`, `session.ended`.
- `resource_type text NOT NULL`, `resource_id text NOT NULL`
- `details jsonb NOT NULL DEFAULT '{}'`: never secrets.
- `transaction_id xid8 NOT NULL DEFAULT pg_current_xact_id()`

Written by the datastore adapter in the same transaction as the change it describes. A domain operation that changes something hands its Audit Event to the datastore port alongside the change, so the port contract ("all or nothing") covers both.

Project 2 onward adds actions such as `newsletter.created` and `subscription.removed`. Public operations with no Account (Subscribe, Confirm, Unsubscribe) will need an Actor kind for "the Subscriber, via a token"; that is decided in those projects.

### `change_records`

- `id bigint GENERATED ALWAYS AS IDENTITY` PK
- `changed_at timestamptz NOT NULL DEFAULT now()`
- `table_name text`, `operation text` (`INSERT`/`UPDATE`/`DELETE`)
- `row_id text`: the primary key of the changed row.
- `old_row jsonb NULL`, `new_row jsonb NULL`: the row as JSON with the excluded columns removed.
- `db_user text`: `session_user`, the role that logged in. Not `current_user`: the trigger function is `SECURITY DEFINER` (see "Database roles"), so inside it `current_user` is always the owner role.
- `application_name text`, `client_addr inet`
- `app_actor text NULL`: `current_setting('jarida.actor', true)`, set by the application with `SET LOCAL` in each audited transaction. Informational only; the transaction id is the reliable link.
- `transaction_id xid8 NOT NULL DEFAULT pg_current_xact_id()`

One generic trigger function, attached per table with its excluded columns as trigger arguments:

```sql
CREATE TRIGGER accounts_changes AFTER INSERT OR UPDATE OR DELETE ON accounts
  FOR EACH ROW EXECUTE FUNCTION record_change();
CREATE TRIGGER credentials_changes AFTER INSERT OR UPDATE OR DELETE ON credentials
  FOR EACH ROW EXECUTE FUNCTION record_change('password_hash');
CREATE TRIGGER invites_changes AFTER INSERT OR UPDATE OR DELETE ON invites
  FOR EACH ROW EXECUTE FUNCTION record_change('token_hash');
CREATE TRIGGER audit_events_tampering AFTER UPDATE OR DELETE ON audit_events
  FOR EACH ROW EXECUTE FUNCTION record_change();
```

Audited in this project: `accounts`, `credentials` (minus `password_hash`), `invites` (minus `token_hash`), and `UPDATE`/`DELETE` on `audit_events` (Audit Events are append-only, so any such change is tampering). Not audited: `refresh_tokens`, `login_attempts`, `change_records`. Later projects add `newsletters`, `subscriptions` and `subscribers` (minus `name` and `email`).

**The rule that makes detection work:** every write the application makes to an audited table happens in a transaction that also writes an Audit Event. Consequences:

- No "last login" column on `accounts`. Session starts are Audit Events instead.
- Migrations that change rows in audited tables `SET LOCAL jarida.actor = 'migration:<name>'`, and the detection query ignores Change Records with an `app_actor` starting `migration:`.

The detection query, which should live in `docs/` or as a `make` target:

```sql
SELECT c.* FROM change_records c
WHERE NOT EXISTS (SELECT 1 FROM audit_events a WHERE a.transaction_id = c.transaction_id)
  AND coalesce(c.app_actor, '') NOT LIKE 'migration:%';
```

### Database roles

Today the app connects as `jarida-user`, which also runs the migrations and owns every table. With that role, anyone holding the app's credentials could delete Change Records or disable the triggers. So there are now two roles:

- **Owner role** (`jarida-user` locally, renamed or kept as the builder prefers): owns the schema and every table, runs migrations, runs `make db.prepare`, and is what an operator uses to read the audit trail and run the detection query.
- **Runtime role** (`jarida_app`, a fixed name that migrations refer to): the login role the server and the CLI connect as. It owns nothing, so it cannot `ALTER`, `DROP`, `TRUNCATE` or disable triggers on any table.

Grants, written in migrations:

- Business tables (`subscribers`, `subscriptions`, `subscription_tokens`, `accounts`, `credentials`, `invites`, `refresh_tokens`, `login_attempts`): only the privileges the code uses (`SELECT`, `INSERT`, `UPDATE`, plus `DELETE` where a flow deletes, such as pruning `login_attempts`).
- `audit_events`: `INSERT` and `SELECT` only. No `UPDATE`, `DELETE` or `TRUNCATE`.
- `change_records`: nothing. The runtime role can neither read nor write it. Rows are written only by `record_change()`, which is `SECURITY DEFINER`, owned by the owner role, with `SET search_path = pg_catalog, public`. So the app cannot forge Change Records either.
- No `ALTER DEFAULT PRIVILEGES`. A new table is inaccessible to the app until its migration grants access explicitly, which fails loudly in the integration tests rather than quietly over-granting.

Who creates the runtime role: roles are cluster-wide and have passwords, so a migration does not create it. It is created by provisioning: the compose init script, the CI and testcontainers setup, and, in production, whoever provisions the database. Migrations only `GRANT` to it, and the first migration of this project grants on the existing tables as well.

What this still does not stop: someone with the owner role's credentials or superuser access. That is accepted; those credentials are not on the app's servers.

## Flows

### Bootstrap and recovery (CLI)

A subcommand of the `jarida` binary, built from the same configuration and composition root as the server, so it connects with the same settings and calls the same domain service:

- `jarida admin create-owner --email <email>`: creates an Active Owner with a password. Refused if an Account with that email exists.
- `jarida admin reset-password --email <email>`: sets a new password on an Active Account and revokes all its Sessions.

The password is read from a no-echo prompt, or from stdin with `--password-stdin` for scripts. Never from an argument, because arguments land in shell history and process lists. Both write an Audit Event with `actor_kind = 'cli'` and the OS user in `actor_detail`.

### Login

`POST /api/v1/auth/login` `{email, password}`

1. Check the login rate limit for that email (default 5 failures per 15 minutes, configurable). Over the limit: `429` with when to retry, without checking the password.
2. Find the Account and its password Credential. Whether or not one exists, run argon2 verification (against a fixed dummy hash when there is none), so timing does not reveal whether the account exists.
3. Wrong password, unknown email, or an Account that is not Active: record the failure and return `401` with one generic message.
4. Success: record it, start a Session (new `session_id`, first refresh token), write a `session.started` Audit Event, and return:

```json
{ "access_token": "...", "token_type": "Bearer", "expires_in": 900, "refresh_token": "..." }
```

### Access tokens

- A JWT signed with HS256 using `auth.secret_key`. Claims: `sub` (Account id), `sid` (Session id), `iat`, `exp`, `iss`, `aud`. No role claim: the role is read from the database on every request (below), so a change of role takes effect immediately.
- Lifetime from `auth.expiration_in_minutes` (default 15).
- Every authenticated request: verify the signature and expiry, then load the Account and require `status = 'active'`, and require the Session to be live (not revoked). That is one indexed lookup per request, which the admin API's traffic easily affords, and it makes removal and logout immediate.
- An actix extractor (for example `AuthenticatedAccount`) does this and hands the handler an Actor. The handler passes the Actor into the domain request. Permission checks happen in the domain (below), not in the extractor.

### Refresh and logout

`POST /api/v1/auth/refresh` `{refresh_token}`

- Look up by hash. Valid when not expired, not replaced, not revoked, and its Account is Active.
- Rotate: mark it replaced, issue a new refresh token in the same Session with a fresh expiry (`auth.refresh_expiration_in_days`, default 7), and issue a new access token. The response has the same shape as login.
- **Reuse detection:** presenting a token that was already replaced means the chain has been copied. Revoke the whole Session, write a `session.revoked` Audit Event (reason: refresh token reuse), and return `401`.

`POST /api/v1/auth/logout` `{refresh_token}`: revoke the Session and write `session.ended`. It returns `204` even for an unknown token.

`auth.refresh_key` is no longer needed (refresh tokens are opaque, not signed), so remove it from config.

### Browser later

The refresh handler gets the refresh token through one function. Today that function reads the JSON body. When a browser admin frontend exists, it will also read an `HttpOnly; Secure; SameSite=Strict` cookie scoped to the refresh path, login and refresh will set it, and CORS will need `supports_credentials` for the admin origin. None of that is built now.

### Authorization

Roles map to permissions in one place in the domain, for example `Role::can_manage_admins()`. Handlers and services ask about the permission, never compare roles. In this project:

| Operation | Owner | Admin |
|---|---|---|
| Log in, refresh, log out, see self (`GET /api/v1/admin/me`) | yes | yes |
| Invite, resend or revoke an Invite, remove an Admin, list Accounts | yes | no |

An Admin who calls an Owner-only endpoint gets `403`.

### Inviting an Admin

All Owner-only. Paths are suggestions.

- `POST /api/v1/admin/accounts` `{email}`: creates an **Invited** Admin Account and an Invite, writes `account.invited`, and emails the Invite. If the email belongs to an Invited Account, this resends (as below). If it belongs to an Active Account, it is refused with `409`. If it belongs to a Removed Account, the same Account goes back to Invited with a new Invite, which keeps one Account per person across their history.
- `POST /api/v1/admin/accounts/{id}/invite`: resend. Revokes the usable Invite and issues a new one with a fresh expiry.
- `DELETE /api/v1/admin/accounts/{id}/invite`: revoke the usable Invite. The Account stays Invited, with no usable Invite.
- `DELETE /api/v1/admin/accounts/{id}`: remove. The Account becomes Removed, every Session is revoked, any usable Invite is revoked, and `account.removed` is written. The last Active Owner cannot be removed (`409`). The row is not deleted, because Audit Events reference it.
- `GET /api/v1/admin/accounts`: list Accounts with role and status.

Invite expiry defaults to 72 hours (configurable).

### Accepting an Invite

`POST /api/v1/auth/invites/accept` `{token, password}`, unauthenticated.

- Valid when the hashed token matches a usable Invite. Otherwise `400`, with one generic message for unknown, used, revoked and expired tokens.
- Sets the password Credential, marks the Invite used, makes the Account Active, writes `account.activated` with the Account as Actor, and returns `204`. The new Admin then logs in.

The email carries the token in a link built from a configurable URL (`admin.invite_url`, with the token appended as a query parameter). Until a frontend exists, that URL can point at documentation, and accepting is done with the POST above.

### Passwords

- argon2id with the parameters already in `password_hashing` (memory 64 MiB, time 3, parallelism 4). Hashing runs off the async executor (`spawn_blocking`).
- Length 12 to 128 characters, counted as Unicode characters. The upper bound stops very long inputs from being used to load the hasher. No composition rules (NIST SP 800-63B).
- A `Password` value object enforces this. It holds a `SecretString` and has no `Debug` that shows it.

### Email

Invites use the existing `EmailSenderPort` with a new method (for example `send_invite(email, invite_link)`) on both the log and Resend adapters. The order matches Subscribe today: commit, then send. Keep that commit-then-send boundary in one place in the service, so a later outbox relay replaces it without touching the rest. If sending fails after the commit, the Owner gets an error and resends. The Invite exists, and resending revokes it.

## Configuration

- `auth.secret_key`: required. Remove its default from `base.yaml`. Keep a development value in `local.yaml` and `docker.yaml` only, and make startup fail with a clear message if it is missing or shorter than 32 bytes.
- Remove `auth.refresh_key`.
- Keep `auth.expiration_in_minutes` (15) and `auth.refresh_expiration_in_days` (7).
- New: invite expiry hours (72), invite URL, login rate limit (5 failures per 15 minutes).
- Settings structs under `app/config/` for `auth` and `password_hashing` (today they are ignored YAML).
- `database.username` / `database.password` become the **runtime role's** credentials (`jarida_app`) in `local.yaml`, `docker.yaml` and production. The owner role's credentials are not app settings: they are the `DATABASE_URL` that sqlx-cli, `make db.prepare` and the migration targets use, and the superuser that compose and testcontainers start with.
- `compose.yaml` / `init-db.sh`: create `jarida_app` with its development password on first boot. Both CI configs and the testcontainers setup do the same before migrating.

## Testing

Per AGENTS.md: domain services with in-memory adapters (permissions, the last-Owner rule, Invite rules, refresh rotation and reuse), handlers with stubbed services (status codes, the generic login and invite errors, `401` versus `403`), value objects in place (`Password`). Integration tests with real Postgres for:

- the Audit Event and the change committing or rolling back together
- the triggers writing Change Records with the excluded columns absent
- the detection query finding a change made with raw SQL and not finding one made through the service
- uniqueness of hashed tokens, and the at-most-one-password constraint
- the runtime role cannot `UPDATE`, `DELETE` or `TRUNCATE` `audit_events`, cannot read or write `change_records`, and cannot `ALTER TABLE ... DISABLE TRIGGER`; each attempt fails with a permission error

`tests/conf/` changes to match: start the container as the superuser, create `jarida_app`, run migrations as the owner, point `spawn_app()` at `jarida_app`, and keep `get_test_db().pool()` on the owner, so tests can still assert on any table, `change_records` included.

## Left to the builder

- Crate choices (`jsonwebtoken`, `argon2`, `sha2`, CLI parsing). They must sit outside `domain`, behind ports such as `PasswordHasherPort` and `AccessTokenIssuerPort`.
- How the CLI subcommand fits beside `src/bin/server` (one binary with subcommands, or a second binary sharing the composition root).
- Whether `EmailAddress` moves to a shared module or `access` gets its own type. It must not create a dependency from `access` on `newsletter`.
- Exact paths, DTO names and error enum shapes, within the conventions.
- How the in-memory test adapters model transactions.

## Calls made by the designer (check these)

- Refresh tokens are opaque and stored in Postgres, not signed JWTs and not in Redis.
- The role is not in the JWT. Every request reads the Account, so removal, logout and role changes are immediate.
- A Removed Account is re-invited as the same Account, not a new one.
- The Owner reads the audit trail with SQL. No endpoint.
- The login rate limit is per email in Postgres. Per IP is unreliable behind proxies and is not built.
- The invite email links to a configurable URL; until a frontend exists, acceptance is an API call.
- Refresh sessions slide (7 days from the last refresh), with no absolute lifetime cap.
- Rotation is atomic (`UPDATE ... WHERE replaced_at IS NULL AND revoked_at IS NULL RETURNING`). Two concurrent refreshes with the same token therefore look like reuse, and the Session is revoked. There is no grace window: API clients refresh one at a time. Revisit when a browser frontend with several tabs exists.
- `login_attempts` rows older than the rate-limit window are not needed. Delete them opportunistically on login, or leave them until there is a scheduled job. Either is fine at this volume.
- Failed logins are not Audit Events. They are in `login_attempts`, which the Owner can query.
- The runtime role gets no read access to `change_records`, so out-of-band detection is an operator task run as the owner role, not something the app can do or hide.
- Every migration grants explicitly; there are no default privileges.
- Account email addresses and Subscriber email addresses are independent. The same address can be both, with no link between them until project 4.

## Questions answered by the user

- **Separate database role for append-only audit tables:** yes, in this project. See "Database roles".

## Decided for later projects (not built here)

### Project 2: Newsletters

- A `newsletters` table and a Newsletter entity. An Admin creates one with a **name** (unique), a **description** and optional **icon** and **banner** images. The server generates the **slug** from the name, and it never changes.
- Images are attached after creation through pre-signed uploads only: the server issues a pre-signed POST with content-length and content-type conditions and records the object key as pending, the client uploads directly to object storage, and the client calls a completion endpoint where the server HEADs the object before showing it. No background worker. No hotlinked URLs.
- A public read endpoint lists Newsletters for the frontend.
- Subscribing moves to `POST /newsletters/{id}/subscriptions`. `subscriptions` gains `newsletter_id`, existing rows go to one default Newsletter, and the confirmed-per-subscriber unique index and the latest-subscription index become per `(subscriber_id, newsletter_id)`.
- Current Subscription and Duplicate Subscription become per (Subscriber, Newsletter). Every Subscription is confirmed on its own; Confirmed means "agreed, from their inbox, to this Newsletter". Update `CONTEXT.md`, which says there is exactly one Newsletter.
- The confirmation email names the Newsletter. Confirm links work as now.
- **The first Subscriber Name given wins.** Subscribe never renames an existing Subscriber. This fixes the current behaviour where an unconfirmed Subscribe renames the Subscriber, which multiple Newsletters would make reachable on someone else's Confirmed Subscriptions. Changing a name waits for Subscriber accounts.
- The Confirmation Request Limit stays per email address, across Newsletters, with the default unchanged. No batch subscribe.

### Project 3: Unsubscribe and Removal

- Subscription Status gains ended states (Unsubscribed, Removed) with `ended_at`.
- A separate long-lived unsubscribe token per Subscription, stored hashed, usable without logging in (one-click `List-Unsubscribe`, RFC 8058). The Confirmation Token is not reused for this.
- Fix: Confirming an ended Subscription with an old Confirmation Token must be refused, not revive it (`service.rs` short-circuits only on Confirmed, and `Subscription::confirm` only refuses Expired).
- Fix: `Subscription::is_current` must mean "Confirmed, or Pending and not Expired", not `!is_expired`, so that subscribing again after an Unsubscribe creates a new Subscription instead of failing.
- Open for that project: whether there is an "unsubscribe from everything" (a Subscriber-level suppression).

### Project 4: Subscriber accounts

- Subscribers who log in, reusing the Account and Credential model from this project. Name changes live here.
