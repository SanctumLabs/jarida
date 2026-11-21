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
| `POST` | `/api/v1/newsletters/{id}/subscriptions` | `{name, email}` | `202`, `400`, `404`, `409`, `429` |
| `GET` | `/api/v1/subscriptions/confirm?token=<token>` | | `200`, `400`, `404`, `410` |
| `POST` | `/api/v1/subscriptions/unsubscribe` | `{token}` | `200`, `400`, `404` |

- **Subscribing** answers `202 Accepted` with only
  `{"newsletter_id": "<id>", "status": "pending"}`, for a new Subscription and for a resend of a
  Pending one alike. The Subscription waits for its Subscriber to confirm it from the email, and the
  response reveals nothing stored about the email address: not the Subscriber Name, nor any id.
- Subscribing is to one Newsletter, by its id. Only a Published Newsletter accepts it: a Draft,
  a Deleted or an unknown Newsletter, and a malformed id, all get `404 newsletter not found`. A
  Subscriber who already has a Confirmed Subscription to that Newsletter gets `409`. The Subscriber
  Name is the one given the first time an email address subscribed, to any Newsletter; subscribing
  again never changes it. At most 3 Confirmation Requests an hour go to one email address, across
  all Newsletters (`subscriptions.confirmation_requests_per_period`), then `429` with `Retry-After`.
- **Confirming** answers `404` for an unknown token, and `410` for an Expired Subscription, a
  Deleted Newsletter (`this newsletter is no longer available`) or a Subscription that has ended
  (unsubscribed, removed or closed). An Expired Subscription and one of a Deleted Newsletter stay
  Pending; if the Newsletter is Restored, the same link works again within the Confirmation
  Window. An ended Subscription never comes back: the Subscriber subscribes again, which makes a
  new Pending Subscription.

### Subscription statuses

| Status | Meaning |
|---|---|
| `pending` | Waiting for the Subscriber to confirm from the email. |
| `expired` | Pending past the Confirmation Window. Computed, never stored. |
| `confirmed` | The Subscriber confirmed. |
| `unsubscribed` | The Subscriber ended it. |
| `removed` | An Admin ended it. |
| `closed` | Its Newsletter was purged. |

`unsubscribed`, `removed` and `closed` are final, and each sets `ended_at`.

### Unsubscribing

An unsubscribe link is `subscriptions.unsubscribe_url` with `?token=<Unsubscribe Token>` appended
(`&token=` when the URL already has a query; the service builds it, and no email sends it yet). The token is `<subscription id>.<MAC>`, an HMAC-SHA256 of the
Subscription id under `subscriptions.unsubscribe_secret_key`.

**Opening the link never unsubscribes.** The API has no `GET` for it, so a mail scanner that
fetches the link changes nothing. The page the link opens (served by whatever hosts
`subscriptions.unsubscribe_url`) shows a confirmation button, and only its `POST` ends the
Subscription:

```json
POST /api/v1/subscriptions/unsubscribe
{ "token": "<Unsubscribe Token>" }

{ "status_code": 200, "data": { "newsletter_id": "6f1c...", "newsletter_name": "Weekly Rust",
                                "status": "unsubscribed" } }
```

- A malformed token, a wrong MAC and an unknown Subscription all answer the same `404`.
- A Pending, Expired or Confirmed Subscription ends, whatever the Newsletter's status (Draft,
  Published or Deleted). A Subscription that was unsubscribed, removed or closed already answers
  `200` with its existing status, and nothing is written.
- Only the Subscriber's own link works. A Confirmation Token never unsubscribes, and an
  Unsubscribe Token never confirms.

## Newsletters

A Newsletter is a publication people subscribe to. It is a Draft until an Admin publishes it, and
only a Published Newsletter is public: a Draft, a Deleted or an unknown Newsletter, and a
malformed id, all get `404`. These routes take no bearer token.

| Method | Path | Answers |
|---|---|---|
| `GET` | `/api/v1/newsletters?page=&per_page=` | `200` Published Newsletters, `400` |
| `GET` | `/api/v1/newsletters/{id}` | `200`, `404` |
| `POST` | `/api/v1/newsletters/{id}/subscriptions` | see Subscriptions |

A public Newsletter looks like this; `icon_url` and `banner_url` are `null` until an image is set,
and otherwise `<storage.cdn_base_url>/<object key>`:

```json
{ "id": "6f1c...", "name": "Weekly Rust", "slug": "weekly-rust", "description": "Notes on the week",
  "icon_url": null, "banner_url": null }
```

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
  appended; `https` is required in production).

## Admin

Every route takes `Authorization: Bearer <access_token>`, and answers `401` without a valid one,
or when the Account was removed or the Session ended. Only an Owner can manage Admins: an Admin
gets `403` on every account route; the Newsletter routes below are open to both.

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

### Managing Newsletters

Owners and Admins can use these routes (bearer token, as above); anyone else gets `403`. A `409`
is a name already taken, or an operation the Newsletter's status does not allow (for example
publishing a Deleted one).

| Method | Path | Body | Answers |
|---|---|---|---|
| `GET` | `/api/v1/admin/newsletters` | | `200` Newsletters in any status |
| `POST` | `/api/v1/admin/newsletters` | `{name, description}` | `201` Newsletter, `400`, `409` |
| `GET` | `/api/v1/admin/newsletters/{id}` | | `200`, `404` |
| `PATCH` | `/api/v1/admin/newsletters/{id}` | `{name?, description?}` | `200`, `400`, `404`, `409` |
| `POST` | `/api/v1/admin/newsletters/{id}/publish` | | `200`, `404`, `409` |
| `DELETE` | `/api/v1/admin/newsletters/{id}` | | `200`, `404`, `409` |
| `POST` | `/api/v1/admin/newsletters/{id}/restore` | | `200`, `404`, `409`, `410` |
| `POST` | `/api/v1/admin/newsletters/{id}/images/{kind}/uploads` | `{content_type, size_bytes}` | `201` upload request, `400`, `403`, `404`, `409` |
| `POST` | `/api/v1/admin/newsletters/{id}/images/{kind}` | `{object_key}` | `200` Newsletter, `400`, `404`, `409` |
| `DELETE` | `/api/v1/admin/newsletters/{id}/images/{kind}` | | `200` Newsletter, `404`, `409` |

`{kind}` is `icon` or `banner`.

- **Name and description.** The name is 1 to 100 characters and unique, ignoring letter case,
  among Newsletters that are not Permanently Deleted; the description is 1 to 2000 characters. The
  slug comes from the name when the Newsletter is created and never changes.
- **Editing** with `PATCH` replaces each field present. A field equal to the stored value is no
  change, and a `PATCH` that changes nothing, `{}` included, answers `200` with the unchanged
  Newsletter and records no Audit Event. A Deleted Newsletter answers `409` either way.
- **Deleting** keeps the Newsletter for the Restore Window (`newsletters.restore_window_days`, 30
  days). While it lasts, `restore` brings the Newsletter back, and Confirming a Subscription to it
  answers `410`. At or after its end the Newsletter is Permanently Deleted: `restore` answers `410`
  and its name is free to use again. The admin responses carry `status`, `restorable_until` and
  `permanently_deleted`.

### Looking up and removing Subscriptions

Owners and Admins (bearer token) can find a Subscriber's Subscription to a Newsletter by email, and
end it without the Subscriber's token.

| Method | Path | Body | Answers |
|---|---|---|---|
| `POST` | `/api/v1/admin/newsletters/{id}/subscriptions/lookup` | `{email}` | `200`, `400`, `401`, `403`, `404` |
| `POST` | `/api/v1/admin/newsletters/{id}/subscriptions/{subscription_id}/removal` | `{reason?}` | `200`, `400`, `401`, `403`, `404` |

- **Lookup** answers `200` with the latest Subscription of that email to the Newsletter:
  `{"subscription_id": "...", "status": "confirmed", "subscribed_at": "...", "ended_at": null}`.
  `status` is `pending`, `expired`, `confirmed`, `unsubscribed`, `removed` or `closed`. An unknown
  email, an email with no Subscription to the Newsletter, and an unknown or purged
  Newsletter all answer the same `404`. It is a `POST` so the email stays out of URLs and logs.
- **Removal** answers `200` with `{"subscription_id": "...", "status": "removed", "ended_at": "..."}`.
  `reason` is optional, at most 500 characters (a blank one counts as none), and goes into the `subscription.removed` Audit
  Event details only. A Subscription that is not on that Newsletter, or a purged
  Newsletter, answers `404`. Removing a Subscription that already ended answers `200` with its
  existing status, writes nothing and records no Audit Event.

Audit Events: `subscription.unsubscribed` (Actor: the Subscriber), `subscription.removed` (Actor:
the Account). When a Permanently Deleted Newsletter is purged (its Name or Slug is claimed again) its
Pending and Confirmed Subscriptions become `closed`, and the one `newsletter.purged` event carries a `closed_subscriptions` count in
its details.

### Newsletter images

An Icon (up to 1 MiB) or a Banner (up to 5 MiB) is `image/png`, `image/jpeg` or `image/webp`. The
image goes straight to object storage, in three steps:

1. **Start.** `POST .../images/{kind}/uploads` with `{"content_type": "image/png", "size_bytes": 2048}`
   answers `201` with a pre-signed request, valid for `storage.upload_expiry_minutes`:

   ```json
   { "status_code": 201, "data": {
       "object_key": "newsletters/<id>/icon/<uuid>",
       "url": "https://...", "method": "PUT",
       "headers": { "content-type": "image/png", "content-length": "2048", "if-none-match": "*" },
       "expires_at": "2026-11-14T12:15:00Z" } }
   ```

2. **Upload.** Make the request as given: `PUT` the image bytes to `url` with exactly the returned
   `headers`, and no bearer token. The signature covers `Content-Type`, `Content-Length` and
   `If-None-Match`, so declare the file's exact size in bytes and send exactly that many bytes,
   with exactly the declared content type; the store refuses anything else with `403`. The signed
   `If-None-Match: *` makes each upload URL work exactly once: once an object is stored under the
   key, a second `PUT` gets `412`. A `412` means the object is already stored: confirm it, or start a new upload.
3. **Confirm.** `POST .../images/{kind}` with `{"object_key": "<the returned key>"}`. The server
   checks the stored object (its size and its magic bytes, not just the declared type), makes it
   the Newsletter's image and deletes the one it replaces. An object that is missing or is not a
   valid image gets `400`, and a key that was not issued for this Newsletter and kind also gets `400`. A Deleted Newsletter
   gets `409`.

`DELETE .../images/{kind}` removes the image.

## Monitoring

| Method | Path | Answers |
|---|---|---|
| `GET` | `/health` | `200` while the server runs |
| `GET` | `/liveness` | `200` while the database answers |

## Configuration

Settings come from `configuration/base.yaml`, then `configuration/<APP_ENVIRONMENT>.yaml`, then
`APP_` environment variables, with `__` for nesting. The newsletter settings are:

| Setting | Default | Meaning |
|---|---|---|
| `newsletters.restore_window_days` | `30` | Days a Deleted Newsletter can be Restored. From 1 to 3650. |
| `storage.endpoint` | none (AWS S3) | URL of an S3-compatible store such as MinIO. |
| `storage.region` | `us-east-1` | |
| `storage.bucket` | `jarida-media` | Bucket the images are stored in. |
| `storage.force_path_style` | `false` | `true` for MinIO and other stores addressed by path. |
| `storage.access_key_id` | none | Required. |
| `storage.secret_access_key` | none | Required. |
| `storage.cdn_base_url` | none | Required. Absolute `http(s)` URL without query or fragment that objects are served from; an image URL is this, a `/` and the object key. |
| `storage.upload_expiry_minutes` | `15` | How long a pre-signed upload stays valid. |
| `subscriptions.unsubscribe_secret_key` | none | Required. At least 32 bytes. Signs Unsubscribe Tokens. |
| `subscriptions.unsubscribe_url` | none | Required, with no default in `base.yaml`; startup fails without it. Absolute `http(s)` URL without a fragment (`https` is required in production): the page an unsubscribe link opens, with `?token=<token>` appended (`&token=` when the URL already has a query). |

`local.yaml` and `docker.yaml` point storage at the MinIO of `compose.yaml` with its development
credentials. Production sets, and startup fails without:

```sh
APP_STORAGE__ACCESS_KEY_ID=...
APP_STORAGE__SECRET_ACCESS_KEY=...
APP_STORAGE__CDN_BASE_URL=https://cdn.example.com/media
# only for a non-AWS store:
APP_STORAGE__ENDPOINT=https://minio.internal:9000
APP_STORAGE__FORCE_PATH_STYLE=true
```

Production also sets the unsubscribe settings, and startup fails if either is missing or invalid:

```sh
APP_SUBSCRIPTIONS__UNSUBSCRIBE_SECRET_KEY=...   # at least 32 bytes, random
APP_SUBSCRIPTIONS__UNSUBSCRIBE_URL=https://example.com/unsubscribe
```

Rotating `unsubscribe_secret_key` invalidates every Unsubscribe link already sent: each answers
`404` until the Subscriber is sent a new one. `local.yaml` and `docker.yaml` carry a development key.

The bucket must serve its objects publicly (or through a CDN) at `cdn_base_url`: the server
never proxies images.

### Bucket CORS rule

A browser uploads with a `PUT` straight to the pre-signed URL, from the admin UI's origin, so the
bucket must allow that cross-origin request. S3 disables CORS by default: until the bucket has a
CORS rule, the browser's preflight fails and no upload starts. Allow `PUT` from the admin UI
origin and the headers the upload sends (`Content-Type`, `Content-Length`, `If-None-Match`):

```json
[
  {
    "AllowedOrigins": ["https://admin.example.com"],
    "AllowedMethods": ["PUT"],
    "AllowedHeaders": ["Content-Type", "Content-Length", "If-None-Match"],
    "MaxAgeSeconds": 3000
  }
]
```

### Production bucket policy

Grant anonymous `s3:GetObject` on `newsletters/*` only, so images are readable at
`cdn_base_url` and nothing else is. Do not grant anonymous listing (`s3:ListBucket`):

```json
{
  "Version": "2012-10-17",
  "Statement": [
    {
      "Effect": "Allow",
      "Principal": "*",
      "Action": "s3:GetObject",
      "Resource": "arn:aws:s3:::<bucket>/newsletters/*"
    }
  ]
}
```

The `mc anonymous set download` in the local `compose.yaml` is broader (it also allows listing
the whole bucket) and is for development only.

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
