# Jarida API

Every route is under `/api/v1`, except the monitoring checks. Request and response bodies are
JSON. A response body is an envelope:

```json
{ "status_code": 200, "data": { "...": "..." } }
```

An error carries its message in `data`:

```json
{ "status_code": 401, "data": { "message": "invalid email or password" } }
```

A `204` has no body.

## Subscriptions

| Method | Path | Body | Answers |
|---|---|---|---|
| `POST` | `/api/v1/newsletters/{id}/subscriptions` | `{name, email}` | `200`, `400`, `404`, `409`, `429` |
| `GET` | `/api/v1/subscriptions/confirm?token=<token>` | | `200`, `400`, `404`, `410` |

- **Subscribing** is to one Newsletter, by its id. Only a Published Newsletter accepts it: a Draft,
  a Deleted or an unknown Newsletter, and a malformed id, all get `404 newsletter not found`. A
  Subscriber who already has a Confirmed Subscription to that Newsletter gets `409`. The Subscriber
  Name is the one given the first time an email address subscribed, to any Newsletter; subscribing
  again never changes it. At most 3 Confirmation Requests an hour go to one email address, across
  all Newsletters (`subscriptions.confirmation_requests_per_period`), then `429` with `Retry-After`.
- **Confirming** answers `404` for an unknown token, and `410` for an Expired Subscription or a
  Deleted Newsletter (`this newsletter is no longer available`). The Subscription stays Pending in
  both cases; if the Newsletter is Restored, the same link works again within the Confirmation
  Window.

## Authentication

These routes take no bearer token.

| Method | Path | Body | Answers |
|---|---|---|---|
| `POST` | `/api/v1/auth/login` | `{email, password}` | `200` tokens, `401`, `429` |
| `POST` | `/api/v1/auth/refresh` | `{refresh_token}` | `200` tokens, `401` |
| `POST` | `/api/v1/auth/logout` | `{refresh_token}` | `204` |
| `POST` | `/api/v1/auth/invites/accept` | `{token, password}` | `204`, `400` |

Login and refresh answer with the tokens:

```json
{
  "status_code": 200,
  "data": {
    "access_token": "eyJ...",
    "token_type": "Bearer",
    "expires_in": 900,
    "refresh_token": "3f9a..."
  }
}
```

- **Login** answers `401 invalid email or password` for an unknown email, a wrong password and an
  Account that is not Active alike. After 5 failures for an email address in 15 minutes
  (`auth.login_failures_per_period`, `auth.login_failure_period_minutes`) it answers `429` with a
  `Retry-After` header, without checking the password.
- **Access Tokens** last `expires_in` seconds (`auth.expiration_in_minutes`, 15 by default). Send
  one as `Authorization: Bearer <access_token>`.
- **Refresh** replaces the Refresh Token: use the new one next time. A Refresh Token lasts 7 days
  from its last use (`auth.refresh_expiration_in_days`). Presenting one that was already replaced
  ends the whole Session.
- **Logout** ends the Session of the Refresh Token, and answers `204` even for an unknown token.
- **Accepting an Invite** sets the password (12 to 128 characters) and makes the Account Active;
  the Admin then logs in. An unknown, used, revoked or expired token gets `400 invalid or expired
  invite`. The token is in the link of the Invite email (`auth.invite_url`, with `?token=<token>`
  appended).

## Admin

Every route takes `Authorization: Bearer <access_token>`, and answers `401` without a valid one,
or when the Account was removed or the Session ended. Only an Owner can manage Admins: an Admin
gets `403` on every route but `/me`.

| Method | Path | Body | Answers |
|---|---|---|---|
| `GET` | `/api/v1/admin/me` | | `200` Account |
| `GET` | `/api/v1/admin/accounts` | | `200` Accounts, `403` |
| `POST` | `/api/v1/admin/accounts` | `{email}` | `201` Account, `400`, `403`, `409` |
| `POST` | `/api/v1/admin/accounts/{id}/invite` | | `204`, `403`, `404`, `409` |
| `DELETE` | `/api/v1/admin/accounts/{id}/invite` | | `204`, `403`, `404` |
| `DELETE` | `/api/v1/admin/accounts/{id}` | | `204`, `403`, `404`, `409` |

An Account looks like this; `role` is `owner` or `admin`, `status` is `invited`, `active` or
`removed`:

```json
{ "id": "6f1c...", "email": "admin@example.com", "role": "admin", "status": "invited" }
```

- **Inviting** (`POST /accounts`) creates an Invited Admin and emails them an Invite, which expires
  after 72 hours (`auth.invite_expiry_hours`). Inviting an Invited Account sends a fresh Invite;
  inviting a Removed one invites the same Account again; an Active one gets `409`.
- **Resending** (`POST /accounts/{id}/invite`) replaces the usable Invite with a new one, so the
  old link stops working. An Active Account gets `409`.
- **Revoking** (`DELETE /accounts/{id}/invite`) stops the usable Invite working. The Account stays
  Invited.
- **Removing** (`DELETE /accounts/{id}`) makes the Account Removed and ends its Sessions at once:
  its Access Tokens and Refresh Tokens stop working. The last Active Owner cannot be removed
  (`409`).

## Monitoring

| Method | Path | Answers |
|---|---|---|
| `GET` | `/health` | `200` while the server runs |
| `GET` | `/liveness` | `200` while the database answers |

## Command line

The server binary also creates the first Owner and resets passwords. It reads the same
configuration as the server (`APP_ENVIRONMENT` and `APP_` variables), connects as the same
database role, and records an Audit Event with the command line and `$USER` as Actor. With no
command, it serves the API.

```sh
# Create an Active Owner. Refused if an Account has the email.
jarida_server admin create-owner --email owner@example.com

# Set a new password on an Active Account and end all its Sessions.
jarida_server admin reset-password --email owner@example.com
```

Each asks for the password twice, without echoing it. For scripts, `--password-stdin` reads it
from the first line of stdin instead (only the line ending is removed):

```sh
printf '%s\n' "$OWNER_PASSWORD" | jarida_server admin create-owner --email owner@example.com --password-stdin
```

A password is never an argument, because arguments land in shell history and process lists. From
a checkout, run it with `cargo run --bin jarida_server -- admin create-owner --email <email>`.

## Audit trail

Every change the application makes to `accounts`, `credentials` and `invites` is stored with an
Audit Event in the same transaction, and a trigger writes a Change Record for every change to
those tables, however it was made, and for any update or delete of an Audit Event. A Change Record with no Audit Event in its transaction was made
outside the application, for example with `psql`. List them as the owner role (not `jarida_app`,
which cannot read Change Records):

```sh
make db.audit.unmatched DATABASE_URL=postgres://<owner>:<password>@localhost:5432/jaridadb
```

Each row names the table, the operation, the changed row and the database role that made the
change (`db_user`).
