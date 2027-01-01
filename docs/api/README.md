# Jarida API

Every route is under `/api/v1`, except the monitoring checks. Request and response bodies are
JSON. A route that takes a JSON body answers `415` when the request has no
`Content-Type: application/json`, an empty request included. That `415` comes from actix-web with
a plain-text body, not the envelope below (#26). The one-click Unsubscribe route takes a form, not
JSON, and answers any other body with `400`. A response body is an envelope:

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
| `POST` | `/api/v1/subscriptions/unsubscribe/one-click?token=<token>` | form `List-Unsubscribe=One-Click` | `200`, `400`, `500` |

- **Subscribing** answers `202 Accepted` with only
  `{"newsletter_id": "<id>", "status": "pending"}`, for a new Subscription and for a resend of a
  Pending one alike. The Subscription waits for its Subscriber to confirm it from the email, and the
  response reveals nothing stored about the email address: not the Subscriber Name, nor any id.
- Subscribing is to one Newsletter, by its id. Only a Published Newsletter accepts it: a Draft,
  an Unpublished, a Deleted or an unknown Newsletter, and a malformed id, all get
  `404 newsletter not found`. A Subscriber who already has a Confirmed Subscription to that
  Newsletter gets `409`. The Subscriber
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
(`&token=` when the URL already has a query; the service builds it, and every Issue Email's footer carries it). The token is `<subscription id>.<MAC>`: the MAC is an HMAC-SHA256, under
`subscriptions.unsubscribe_secret_key`, of the label `jarida.unsubscribe.v1` and a NUL byte
followed by the Subscription id's 16 bytes, written as 64 lowercase hex characters.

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

**One-click Unsubscribe** (RFC 8058) is the request a mailbox provider sends when a reader presses
its own Unsubscribe button: a `POST` to the `List-Unsubscribe` URL, with the token in its query
and the form body `List-Unsubscribe=One-Click` (`application/x-www-form-urlencoded` or
`multipart/form-data`). It is the same Unsubscribe. Every such request answers `200` with no body,
whatever the token, so the provider does not retry and nobody learns whether a token was issued; a
missing token or any other body answers `400`. A failure on the server's side (the database, for
example) answers `500`, so the provider retries. Every Issue Email carries this URL in its
`List-Unsubscribe` header, with `List-Unsubscribe-Post`, when the application's URL is `https`;
over plain `http` (local development) the headers are left out.

## Newsletters

A Newsletter is a publication people subscribe to. It is a Draft until an Admin, or the Verified
Publisher who owns it, publishes it, and only a Published Newsletter is public: a Draft, an
Unpublished, a Deleted or an unknown Newsletter, and a malformed id, all get `404`. These routes
take no bearer token.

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
  Account that is not Active (an Unverified Publisher included) alike. After 5 failures for an
  email address in 15 minutes (`auth.login_failures_per_period`,
  `auth.login_failure_period_minutes`) it answers `429` with a `Retry-After` header, without
  checking the password.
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

## Publishers

A Publisher is someone who signs up, has their Publisher Profile checked by an Admin, and then
runs their own Newsletters. A Publisher logs in, refreshes and logs out with the
[Authentication](#authentication) routes, like an Admin.

### Signing up and verifying the Email Address

These routes take no bearer token.

| Method | Path | Body | Answers |
|---|---|---|---|
| `POST` | `/api/v1/publishers/sign-up` | `{email, display_name}` | `202`, `400` |
| `POST` | `/api/v1/publishers/verify-email` | `{token, password}` | `200`, `400`, `404`, `410` |
| `POST` | `/api/v1/publishers/resend-verification` | `{email}` | `202`, `400` |

- **Sign-up** takes no password. It answers `202` with
  `{"message": "if this address can be used, a verification link is on its way"}` whatever
  happened, so the answer never tells whether the address has an Account:
  - a new address gets an Unverified Publisher Account, a Publisher Profile holding the display
    name, and a verification email;
  - the address of an Unverified Publisher gets a fresh verification email, as with resend;
  - the address of any other Account gets an email saying someone tried to sign up with it,
    and to log in if it was them or contact the service operator if they can't (there is no
    self-service password reset), and nothing is created.

  A malformed email or display name (1 to 100 characters) is `400`. The `202` is sent before the
  sign-up is carried out, so how long the answer takes tells nothing either; a failure is logged,
  never answered. The verification email can therefore arrive a moment after the `202`.
- **The verification email** carries a link to `publishers.verification_url` with
  `?token=<Verification Token>` appended (`&token=` when the URL already has a query). The page it
  opens asks the Publisher to choose a password, then posts the token and the password to
  `verify-email`. A Verification Token works once and expires after
  `publishers.verification_expiry_hours` (24). Only the newest link works: a resend replaces
  the token, even one already looked up by a verification in flight.

  Because the token arrives in the link's query string, the frontend verification page must
  send `Referrer-Policy: no-referrer`, and must not load any third-party asset (script, style,
  font, image or analytics) before it has posted the token. Otherwise the full URL, token
  included, can leak to those third parties in the `Referer` header or their logs.
- **Verifying** sets the password (the same rules as an Invite: 12 to 128 characters) and makes
  the Account Active in one step; the Publisher then logs in. It answers `200`
  `{"message": "your email address is verified; you can log in"}`, `400` for a password that
  breaks the rules (the token stays usable), `404 unknown verification token` for an unknown,
  malformed or used token, and `410` for an expired one.
- **Resending** answers `202` with the same body as sign-up, whatever the address, and like
  sign-up answers before the work is done. Only an Unverified Publisher's address gets a new
  verification email; it replaces the old token.
- Sign-up and resend share one limit per address: at most 3 verification requests in any 60
  minutes (`publishers.verification_requests_per_period`,
  `publishers.verification_request_period_minutes`). A request over the limit still answers
  `202`, but sends nothing. A brand-new address still gets its Account; it can resend later.
- Sign-up and resend also share one limit per client IP, across all addresses: at most
  `publishers.sign_up_requests_per_ip` (10) in a window of `publishers.sign_up_ip_period_minutes`
  (60) that starts at the client's first request. Over it the answer is
  `429 too many sign-up requests from your network; try again later` with a `Retry-After` header
  (seconds until the window ends), given before the request body is read or any other work is
  done. It says nothing about any Account, so it keeps the timing rule. A client is an IPv4
  address, or an IPv6 `/64` (one subscriber usually holds a whole `/64`, so all of its addresses
  share one budget). The windows are kept in memory, so the limit is **per server instance**:
  behind a load balancer with several instances a client gets this many per instance. At most
  `publishers.max_sign_up_clients` (100 000) clients are tracked; when that many windows are all
  still running, a new client gets the same `429` (fail closed) and a warning is logged.
- The client IP is the TCP peer address (`publishers.client_ip_header: none`). Behind reverse
  proxies, name the one header they append the client address to: `x_forwarded_for` or
  `forwarded`. Only that header is read; the other is ignored, since a proxy that appends to one
  passes the client's own copy of the other through untouched. The client IP is the entry
  `publishers.trusted_proxy_hops` (1) from the right: with one proxy, the right-most entry, the
  address that proxy saw; with two chained proxies, the second from the right, and so on.
  Entries further left are whatever the client sent and are never used. A missing or malformed
  header, fewer entries than trusted hops, or an entry that is not an IP (`unknown`, an
  obfuscated node) falls back to the peer address. Never name a header your proxies do not set,
  or any client can pick its own IP.
- Recorded verification requests older than the per-address period are deleted by a background
  task every 15 minutes (and at startup), so the request log stays bounded. The task stops with
  the server.
- At most `publishers.max_pending_sign_ups` (32) sign-ups and resends are carried out at once,
  across all addresses. One that arrives while that many are still running is dropped: it
  answers the same `202`, does nothing (no Account, no email) and is logged as a warning without
  the address. The caller can try again later.
- The email itself is recorded in the outbox with the sign-up or resend, and the outbox relay
  sends it after the `202` (about a poll interval later), retrying while the email provider is
  down. Every branch that is under the limit records one: a verification email, or an
  already-registered email for any other Account. The relay sends the already-registered email
  to any Account that is not Removed, whatever its role, so a Publisher, an Admin or the Owner
  learns that someone tried to sign up with their address. For a Removed Account it is
  discarded.

### The Publisher API

Every route under `/api/v1/publisher` takes `Authorization: Bearer <access_token>` and answers
`401` without a valid one. Only Publishers may use it: an Owner or Admin gets
`403 only a publisher can do this` on every route. Conversely, a Publisher gets
`403 only an owner or admin can do this` on every `/api/v1/admin/...` route.

| Method | Path | Body | Answers |
|---|---|---|---|
| `GET` | `/api/v1/publisher/profile` | | `200` Profile |
| `PATCH` | `/api/v1/publisher/profile` | any of the Profile fields | `200` Profile, `400`, `409` |
| `POST` | `/api/v1/publisher/profile/review` | | `200` Profile, `400`, `409` |

A Profile looks like this; unset optional fields are `null`:

```json
{ "display_name": "Ada", "legal_name": "Augusta Ada King", "organisation": null,
  "website": "https://ada.example.com", "description": "Notes on computing", "country": "GB",
  "postal_address": "1 Ngong Road\nNairobi", "review_status": "awaiting_review", "review_requested_at": "2026-11-25T10:00:00Z" }
```

| Field | Rules |
|---|---|
| `display_name` | Required, 1 to 100 characters. Will be shown publicly beside their Newsletters. |
| `legal_name` | At most 100 characters. Required for review. |
| `organisation` | Optional, at most 100 characters. |
| `website` | Optional, an absolute `http(s)` URL. |
| `description` | At most 2000 characters: what they will publish. Required for review. |
| `country` | Optional, an ISO 3166-1 alpha-2 code such as `GB`. |
| `postal_address` | At most 300 characters, line breaks allowed. Printed in the footer of every Issue Email. Required for review and to Send. |

- **Editing** with `PATCH` replaces each field present and keeps the rest. `null` clears
  `organisation`, `website` or `country`; `display_name`, `legal_name`, `description` and
  `postal_address` can be replaced but not cleared (`400`). A `409` means the Profile kept changing under the request; try
  again.
- On a `verified` Profile, changing `legal_name` or `organisation` moves it to
  `awaiting_re_review`. No other edit changes the Review Status. A `suspended` Publisher may still
  edit; a legal name or organisation change then sends them to re-review when they are reinstated.
- **Requesting review** is allowed from `not_submitted` or `rejected`, and moves the Profile to
  `awaiting_review`. Without a legal name, a description and a postal address it
  answers `400 these fields are needed for review: legal_name, description, postal_address` (naming
  what is missing).
  From any other Review Status it answers `409`.

### Review Status

The Review Status belongs to the Publisher Profile, apart from the Account Status:

| Status | Meaning | Publish or republish | Unpublish | Upload images | Other writes |
|---|---|---|---|---|---|
| `not_submitted` | Signed up; never sent for review. | | ✓ | | ✓ |
| `awaiting_review` | First review requested. | | ✓ | | ✓ |
| `verified` | An Admin approved it. | ✓ | ✓ | ✓ | ✓ |
| `rejected` | An Admin rejected it, with a reason. | | ✓ | | ✓ |
| `awaiting_re_review` | Was `verified`, then changed `legal_name` or `organisation`. Live Newsletters stay live. | | ✓ | ✓ | ✓ |
| `suspended` | An Admin suspended the Publisher, with a reason. Read-only. | | | | |

A **reviewed** Publisher is `verified` or `awaiting_re_review`; an **unreviewed** one is
`not_submitted`, `awaiting_review` or `rejected`. "Upload images" is starting and confirming an
Icon or Banner upload: an unreviewed Publisher gets
`403 your publisher profile must be reviewed before you can upload images`, so the service hosts
no images for someone no Admin has approved. Removing an image is one of the other writes, so
anyone who may write can clean up.

Newsletter Names are unique across the service, so an unreviewed Publisher may own at most
`publishers.max_unreviewed_newsletters` (3) Newsletters that are not Permanently Deleted
(Drafts, Published, Unpublished, and Deleted ones still restorable all count). Creating one more
answers `403 your publisher profile must be reviewed before you can create more newsletters`.
Reviewed Publishers, Owners and Admins have no cap.

"Other writes" are creating, editing, deleting and restoring Newsletters, removing their images, and
writing and Cancelling [Issues](#issues). Sending an Issue needs `verified`, as publishing does.
Restoring a Newsletter that was Published when it was deleted publishes it again, so it needs the
right to publish. Unpublishing never does: taking content down is always safe, so every Publisher
but a `suspended` one may unpublish their own live Newsletters (one an Admin published for them,
say), whether or not they may publish. A Publisher who may write but is refused a publish or a
restore that would go live gets `403 your publisher profile must be verified first`. A
`suspended` Publisher gets `403 your publisher profile does not allow changes` on every write,
unpublish and restore included; a publish answers them as above.

| Transition | From | To | By |
|---|---|---|---|
| request review | `not_submitted`, `rejected` | `awaiting_review` | the Publisher |
| verify | `awaiting_review`, `awaiting_re_review` | `verified` | an Admin |
| reject | `awaiting_review`, `awaiting_re_review` | `rejected` | an Admin, with a reason |
| change `legal_name` or `organisation` | `verified` | `awaiting_re_review` | the Publisher |
| suspend | `verified`, `awaiting_re_review`, `rejected` | `suspended` | an Admin, with a reason |
| reinstate | `suspended` | the status before, or `awaiting_re_review` if the legal name or organisation changed while suspended | an Admin |

The Publisher is emailed when an Admin verifies, rejects (with the reason), suspends (with the
reason) or reinstates them. Requesting review and re-review send nothing. The email is recorded
in the outbox with the review and sent by the relay after the answer. A review email still unsent
when a newer one for the same Publisher is recorded is never sent, so after a quick suspend and
reinstate the Publisher gets only the reinstatement email.

### A Publisher's Newsletters

The [Newsletter management routes](#managing-newsletters) are also mounted under
`/api/v1/publisher/newsletters`, with the same bodies and responses:

| Method | Path | Body | Answers |
|---|---|---|---|
| `GET` | `/api/v1/publisher/newsletters` | | `200` their own Newsletters |
| `POST` | `/api/v1/publisher/newsletters` | `{name, description}` | `201`, `400`, `403`, `409` |
| `GET` | `/api/v1/publisher/newsletters/{id}` | | `200`, `404` |
| `PATCH` | `/api/v1/publisher/newsletters/{id}` | `{name?, description?}` | `200`, `400`, `403`, `404`, `409` |
| `POST` | `/api/v1/publisher/newsletters/{id}/publish` | | `200`, `403`, `404`, `409` |
| `POST` | `/api/v1/publisher/newsletters/{id}/unpublish` | | `200`, `403`, `404`, `409` |
| `DELETE` | `/api/v1/publisher/newsletters/{id}` | | `200`, `403`, `404`, `409` |
| `POST` | `/api/v1/publisher/newsletters/{id}/restore` | | `200`, `403`, `404`, `409`, `410` |
| `POST` | `/api/v1/publisher/newsletters/{id}/images/{kind}/uploads` | `{content_type, size_bytes}` | `201`, `400`, `403`, `404`, `409` |
| `POST` | `/api/v1/publisher/newsletters/{id}/images/{kind}` | `{object_key}` | `200`, `400`, `403`, `404`, `409` |
| `DELETE` | `/api/v1/publisher/newsletters/{id}/images/{kind}` | | `200`, `403`, `404`, `409` |

- A Publisher sees and manages only the Newsletters they own (the ones they created). Any other
  Newsletter, another Publisher's or staff's, answers `404` on every route, never `403`, so a
  Publisher cannot learn that it exists. `403` is only about their Review Status (see above).
- **The accepted name leak.** Newsletter names and slugs are unique across all Newsletters,
  whoever owns them. Creating or renaming onto a taken name answers `409 a newsletter with this
  name already exists`, which tells a Publisher that a Newsletter with that name exists, whoever
  owns it and whatever its status. This is a deliberate, accepted leak: it reveals the name only.
- **Staff ids in responses.** A Publisher gets the same Newsletter response as staff, so
  `created_by`, `published_by` and `deleted_by` are Account ids, and may be an Admin's or
  Owner's (an Admin who unpublished, deleted or republished their Newsletter). They are opaque ids
  only: no email or name comes with them.

## Admin

Every route takes `Authorization: Bearer <access_token>`, and answers `401` without a valid one,
or when the Account was removed or the Session ended. Only staff (Owners and Admins) may use the
admin API: a Publisher gets `403 only an owner or admin can do this` on every route under
`/api/v1/admin`, whatever it is. Only an Owner can manage Accounts: an Admin gets `403` on every
account route; the Newsletter and Publisher routes below are open to both.

| Method | Path | Body | Answers |
|---|---|---|---|
| `GET` | `/api/v1/admin/me` | | `200` Account |
| `GET` | `/api/v1/admin/accounts` | | `200` Accounts, `403` |
| `POST` | `/api/v1/admin/accounts` | `{email}` | `201` Account, `400`, `403`, `409` |
| `POST` | `/api/v1/admin/accounts/{id}/invite` | | `204`, `403`, `404`, `409` |
| `DELETE` | `/api/v1/admin/accounts/{id}/invite` | | `204`, `403`, `404` |
| `DELETE` | `/api/v1/admin/accounts/{id}` | | `204`, `403`, `404`, `409` |

An Account looks like this; `role` is `owner`, `admin` or `publisher`, `status` is `unverified`
(a Publisher who has not verified their Email Address), `invited`, `active` or `removed`:

```json
{ "id": "6f1c...", "email": "admin@example.com", "role": "admin", "status": "invited" }
```

`GET /accounts` adds `invite_email` to each: where the email of an Invited Account's current Invite
stands, `pending`, `delivered` (the email service accepted it), `discarded` or `dead` (given up
on; resend the Invite). An expired Invite still counts, so that an email that died in a long
outage stays visible. It is `null` for any other Account, after the Invite is revoked, and once
the email's record is deleted.

- **Inviting** (`POST /accounts`) creates an Invited Admin and emails them an Invite, which expires
  after 72 hours (`auth.invite_expiry_hours`). Inviting an Invited Account sends a fresh Invite;
  inviting a Removed one invites the same Account again; an Active one gets
  `409 the account is already active`. The address of an Active or Removed Publisher Account
  gets `409 this address belongs to a publisher account and cannot be invited as an admin`, and
  nothing changes: an Invite never turns a Publisher into an Admin.
- The address of an **Unverified** Publisher (a sign-up never verified) depends on its link.
  While a verification link is live (neither used, replaced nor expired) it gets
  `409 this address has a pending publisher sign-up; try again after its link expires`. Once
  none is, the sign-up is **abandoned**, since no one proved they hold the address, and the
  Invite takes the Account over in one step: it becomes an Invited Admin (same id), its
  Publisher Profile is deleted (it never logged in, so it owns no Newsletters), its remaining
  verification links stop working, and the Invite is sent. The Audit Event is `account.invited`
  with detail `took_over: abandoned_publisher_sign_up`. Signing up again with an abandoned
  address sends a fresh link instead, as for any Unverified Publisher.
- **Resending** (`POST /accounts/{id}/invite`) replaces the usable Invite with a new one, so the
  old link stops working. An Active Account gets `409`.
- **Revoking** (`DELETE /accounts/{id}/invite`) stops the usable Invite working. The Account stays
  Invited.
- **Removing** (`DELETE /accounts/{id}`) makes the Account Removed and ends its Sessions at once:
  its Access Tokens and Refresh Tokens stop working. The last Active Owner cannot be removed
  (`409`). Removing a Publisher's Account also Unpublishes every Published Newsletter it owns, in
  the same transaction, and keeps their Subscribers. Its Drafts and Unpublished Newsletters stay
  as they are, for staff to manage.

### Managing Newsletters

Owners and Admins can use these routes (bearer token, as above) on every Newsletter, whoever owns
it, and may publish, unpublish and republish any of them, a suspended Publisher's included;
anyone else gets `403`. A `409` is a name already taken, or an operation the Newsletter's status
does not allow (for example publishing a Deleted one). Publishers use the same routes under
[`/api/v1/publisher/newsletters`](#a-publishers-newsletters).

| Method | Path | Body | Answers |
|---|---|---|---|
| `GET` | `/api/v1/admin/newsletters` | | `200` Newsletters in any status |
| `POST` | `/api/v1/admin/newsletters` | `{name, description}` | `201` Newsletter, `400`, `409` |
| `GET` | `/api/v1/admin/newsletters/{id}` | | `200`, `404` |
| `PATCH` | `/api/v1/admin/newsletters/{id}` | `{name?, description?}` | `200`, `400`, `404`, `409` |
| `POST` | `/api/v1/admin/newsletters/{id}/publish` | | `200`, `404`, `409` |
| `POST` | `/api/v1/admin/newsletters/{id}/unpublish` | | `200`, `404`, `409` |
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
- **Publishing** makes a Draft or an Unpublished Newsletter Published (from Unpublished, a
  republish). Publishing a Published Newsletter changes nothing and answers `200`.
- **Unpublishing** takes a Published Newsletter down: it is `unpublished`. See
  [The Unpublished state](#the-unpublished-state).
- **Deleting** keeps the Newsletter for the Restore Window (`newsletters.restore_window_days`, 30
  days). While it lasts, `restore` brings the Newsletter back, and Confirming a Subscription to it
  answers `410`. At or after its end the Newsletter is Permanently Deleted: `restore` answers `410`
  and its name is free to use again. Deleting is allowed from Draft, Published and Unpublished,
  and `restore` returns the Newsletter to the status it had when it was deleted. The admin
  responses carry `status`, `restorable_until` and `permanently_deleted`.
- **Purging** follows within about an hour: the Newsletter leaves every list, `GET` answers `404`,
  and its Subscriptions are `closed`. `restore` still answers `410`.

A Newsletter's `status` is `draft`, `published`, `unpublished` or `deleted`:

```
draft ──publish──▶ published ──unpublish──▶ unpublished
                       ▲                         │
                       └──publish (republish)────┘
draft, published or unpublished ──delete──▶ deleted ──restore──▶ the status before
```

#### The Unpublished state

- An Unpublished Newsletter is hidden from the public, as a Draft is: it is not listed, and the
  public get and subscribe answer `404`. Nothing is sent for it.
- Its Subscriptions are kept: a Pending Subscriber can still confirm, Unsubscribe still works,
  and an Admin can still remove a Subscription.
- It can be edited (name, description and images), deleted and restored.
- Unpublishing an Unpublished Newsletter changes nothing and answers `200`; unpublishing a Draft
  or a Deleted Newsletter answers `409 the newsletter is not published`.
- A Newsletter becomes Unpublished when its owner or staff unpublish it, when its Publisher is
  suspended, and when its Publisher's Account is removed. Its owner may unpublish it in any
  Review Status but `suspended`, and republish it only while `verified`.
- Audit Events: `newsletter.unpublished` (detail `reason: suspended` or `reason: owner_removed`
  when it was not unpublished directly), and `newsletter.published` with detail
  `republish: "true"` for a republish.

### Reviewing Publishers

Owners and Admins (bearer token) review Publisher Profiles. A Publisher gets `403`.

| Method | Path | Body | Answers |
|---|---|---|---|
| `GET` | `/api/v1/admin/publishers?status=&page=&per_page=` | | `200` Publishers, `400` |
| `GET` | `/api/v1/admin/publishers/{id}` | | `200` Publisher detail, `404` |
| `POST` | `/api/v1/admin/publishers/{id}/verify` | `{expected_version}` | `200` Publisher, `400`, `404`, `409` |
| `POST` | `/api/v1/admin/publishers/{id}/reject` | `{reason, expected_version}` | `200` Publisher, `400`, `404`, `409` |
| `POST` | `/api/v1/admin/publishers/{id}/suspend` | `{reason}` | `200` Publisher, `400`, `404`, `409` |
| `POST` | `/api/v1/admin/publishers/{id}/reinstate` | | `200` Publisher, `404`, `409` |

`{id}` is the Publisher's Account id. The list and the actions answer with Publishers like this
(the legal name is left out):

```json
{ "id": "6f1c...", "display_name": "Ada", "organisation": null,
  "review_status": "awaiting_review", "review_requested_at": "2026-11-25T10:00:00Z" }
```

- **The review queue** (`GET /publishers` with no `status`) lists the Publishers
  `awaiting_re_review` first, then those `awaiting_review`, each oldest request first. With
  `?status=<Review Status>` it lists the Publishers in that status instead; an unknown status is
  `400`. `page` starts at 1 and `per_page` defaults to 20. Removed Accounts are left out, and so are
  Accounts that are no longer Publishers (an Invite never makes a Publisher an Admin now, but
  an Account invited back before that rule may still hold its old Profile); the detail of one
  answers `404`.
- **The detail** (`GET /publishers/{id}`) adds the whole Profile, the legal name included, the
  Account's `email` and `created_at`, `status_before_suspend` and `re_review_pending` (set while
  `suspended`), the Profile's `version`, and the Publisher's Newsletters in any status, as
  `{id, name, status}`.
- **Verify and reject take the version the Admin viewed.** `expected_version` is required (`400`
  without it) and is the `version` the detail showed. An Admin decides only on what they saw: if
  the Profile changed since (the Publisher edited it, or another Admin acted), the action answers
  `409 the publisher profile changed since you viewed it`, changes nothing, and the Admin views
  the Publisher again. Suspend and reinstate are safety actions and take no version.
- **Verify** is allowed from `awaiting_review` or `awaiting_re_review`, to `verified`.
- **Reject** is allowed from the same two, to `rejected`. Rejecting a re-review leaves the live
  Newsletters live, but the Publisher can no longer publish more; suspend them to take them down.
- **Suspend** is allowed from `verified`, `awaiting_re_review` or `rejected`, to `suspended`. In
  the same transaction it Unpublishes every Published Newsletter the Publisher owns, keeping
  their Subscribers.
- **Reinstate** is allowed from `suspended`, and returns to the status before the suspension, or
  to `awaiting_re_review` if the legal name or organisation changed while suspended. The
  Newsletters stay Unpublished; the Publisher republishes the ones they want.
- A `reason` is required and at most 1000 characters (`400` otherwise). It is emailed to the
  Publisher and kept in the Audit Event.
- An action from a status that does not allow it answers `409`. An unknown id, or one that is
  not a Publisher's, answers `404 publisher not found`.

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
the Account). When a Permanently Deleted Newsletter is purged, its Pending and Confirmed
Subscriptions become `closed`. No email is sent. Two things purge one:

- The purge worker, at startup and then hourly (Actor: the system). It closes 1000 Subscriptions per
  transaction: the first ones with a `newsletter.purged` event, and each later 1000 with a
  `newsletter.subscriptions_closed` event.
- Someone claiming its Name or Slug first (Actor: the Account). All its Subscriptions close in that
  transaction, with one `newsletter.purged` event.

Each event carries a `closed_subscriptions` count in its details, of what its transaction closed.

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

### Re-driving Dead messages

An email that was rejected, or failed until its attempts ran out, ends Dead and is kept for
`outbox.dead_retention_days` (30). Owners and Admins can look into Dead messages and send them
again.

| Method | Path | Body | Answers |
|---|---|---|---|
| `GET` | `/api/v1/admin/outbox/dead?kind=&issue_id=&before=&limit=` | | `200` Dead messages, `400` |
| `POST` | `/api/v1/admin/outbox/dead/redrive` | `{ids}` or `{kind, issue_id}`, and `accept_duplicates` | `200` `{redriven, held_back, more}`, `400` |

- **Listing** is newest first, 20 at a time (`limit`, at most 100). For the next page pass the
  last `seq` as `before`. Each message has its `kind`, the `reason` it died, its `last_error`, and
  the ids of what it is about, but never an address.
- **Re-driving** takes up to 100 `ids`, or every Dead message of a `kind`, or of one Issue with
  `issue_id`. One call re-drives at most 10,000; repeat it while `more` is `true`. An unknown field is refused.
- **Everything checked at send time still applies**, so a re-driven message can end Discarded: its
  Subscription has Ended, its Newsletter is not Published, its Invite has expired.
- **Duplicates.** The email service may have accepted a message whose attempts all timed out. It
  recognises a repeat for 24 hours, so a message is `duplicate_safe` for about its first 20 hours.
  That is judged when it is re-driven: if delivery then stalls for hours, a duplicate is possible.
  Older ones are counted in `held_back` and left Dead, unless `accept_duplicates` is `true`.
- Re-driven messages go out after new transactional email, so a large re-drive never delays a
  Confirmation Request.
- Each call that re-drives anything is an Audit Event, `outbox.redriven`.

## Issues

An Issue is one piece of writing a Newsletter sends to its Subscribers. These routes take a bearer
token and are mounted twice, with the same bodies and answers: under
`/api/v1/publisher/newsletters/{id}` for the Publisher who owns the Newsletter, and under
`/api/v1/admin/newsletters/{id}` for Owners and Admins, on any Newsletter.

| Method | Path | Body | Answers |
|---|---|---|---|
| `GET` | `/issues?page=&per_page=` | | `200` Issues, `400`, `404` |
| `POST` | `/issues` | `{subject, body}` | `201` Issue, `400`, `403`, `404`, `409` |
| `GET` | `/issues/{issue_id}` | | `200` Issue, `404` |
| `PATCH` | `/issues/{issue_id}` | `{version, subject?, body?}` | `200` Issue, `400`, `403`, `404`, `409` |
| `DELETE` | `/issues/{issue_id}` | | `204`, `403`, `404`, `409` |
| `POST` | `/issues/{issue_id}/send` | `{version}` | `202` Issue, `400`, `403`, `404`, `409` |
| `POST` | `/issues/{issue_id}/cancel` | | `200` Issue, `403`, `404`, `409` |
| `GET` | `/issues/{issue_id}/delivery` | | `200` counts, `404` |

An Issue looks like this:

```json
{ "id": "a3c7...", "newsletter_id": "6f1c...", "subject": "Hello", "body": "# Hello\n\nOur first Issue.",
  "status": "draft", "created_at": "2026-12-29T09:54:10Z", "created_by": "12ef...",
  "sent_at": null, "sent_by": null, "cancelled_at": null, "cancelled_by": null,
  "audience_count": 0, "version": 1 }
```

| Status | Meaning |
|---|---|
| `draft` | Being written. The only status that can be edited, deleted or Sent. |
| `sending` | Sent: its Issue Emails are being recorded in the outbox. |
| `sent` | Every Issue Email owed for it is recorded. They may still be on their way, and until they are delivered it can be Cancelled. |
| `cancelled` | Stopped before every Issue Email was delivered. Final. |

- **Writing.** `subject` is 1 to 200 characters with no line breaks. `body` is Markdown, at most
  100 KiB; raw HTML in it is dropped. Both are required to create an Issue, and neither can be
  cleared. The Newsletter may be in any status but Deleted (`409`). A `suspended` Publisher gets
  `403` on every write.
- **`version`** goes up by one with every stored change. An edit and a Send must name the version
  the caller read. If the Issue changed since, the answer is
  `409 the issue was changed since version 1; it is now version 2` and nothing is written, so what
  goes out is what the sender last saw. An edit that changes nothing keeps the version.
- **Listing** answers newest first. `page` starts at 1; `per_page` is 1 to 100 and defaults to 20.
- A Newsletter the caller may not manage, an unknown Issue and a malformed id all answer `404`.

### Sending

`POST .../send` answers `202` with the Issue `sending`; a worker then records one Issue Email for
each Subscription in the Audience, and the outbox relay delivers them. The Audience is the
Subscriptions that were Confirmed at the moment of Send, so someone who confirms a minute later
gets the next Issue. Read the Issue again to see it become `sent`; `audience_count` is the number of
Issue Emails recorded so far. With no Confirmed Subscriptions it ends `sent` with a count of 0.

| Refused with | When |
|---|---|
| `403` | The caller is not the Newsletter's owning Account. Staff may write and Cancel a Publisher's Issues, never Send them. |
| `403` | The caller is a Publisher who is not `verified`. |
| `409` | The Newsletter is not Published, the Issue is not a `draft`, or `version` is stale. |
| `409` | There is no Postal Address to print in the footer. A Publisher sets `postal_address` on their [Profile](#the-publisher-api); a Newsletter owned by staff uses the `issues.platform_postal_address` setting. |
| `400` | The Issue renders to more than 96 KiB of HTML, which with its footer mailbox providers would clip. |

The content and the Postal Address are fixed at Send. Every Issue Email carries both, the
Subscriber's own [Unsubscribe](#unsubscribing) link in its footer and, when
`application.base_url` is `https`, the `List-Unsubscribe`, `List-Unsubscribe-Post` and `List-Id`
headers.

### Stopping a Send

`POST .../cancel` stops an Issue while it is `sending`, and once it is `sent` for as long as any of
its emails is `pending` (see [An Issue's delivery](#an-issues-delivery)). Emails not yet delivered
are discarded; one already delivered cannot be recalled. A `sent` Issue with nothing `pending`
answers `409`. A Dead email of a Cancelled Issue is discarded if it is re-driven.

Unpublishing the Newsletter (or suspending its Publisher) stops every Issue of it: one still
`sending` becomes `cancelled`, with `cancelled_by` `null`, a `sent` one stays `sent`, and emails not
yet delivered are discarded. Emails to a
Subscription that ends before its turn are discarded too.

Neither is instant. Each instance keeps sending for up to `outbox.bulk.state_ttl_seconds` (2), and
then finishes the batch it has in hand (up to `outbox.bulk.batch_size`, 100): usually a few seconds
in all, longer if the email service is slow. An email already handed to the email service cannot be
taken back.

Audit Events: `issue.created`, `issue.updated`, `issue.deleted`, `issue.sent`,
`issue.finished_sending` (Actor: the system) and `issue.cancelled`.

### An Issue's delivery

`GET /issues/{issue_id}/delivery` says how far an Issue's emails have got.

```json
{ "audience": 5000, "pending": 120, "delivered": 4850, "discarded": 25, "dead": 5 }
```

`delivered` means the email service accepted the email, not that it reached an inbox. Once the
Issue is `sent`, the other four add up to `audience`, also after the emails themselves are deleted.
(For Issues sent before these counts existed, emails already deleted are missing from the four.)
Owners and Admins can [re-drive](#re-driving-dead-messages) the `dead` ones.

## Monitoring

| Method | Path | Answers |
|---|---|---|
| `GET` | `/health` | `200` while the server runs |
| `GET` | `/liveness` | `200` while the database answers |
| `GET` | `/metrics` | The outbox figures in the Prometheus text format |

`/metrics` needs `Authorization: Bearer <monitoring.metrics_token>` (`APP_MONITORING__METRICS_TOKEN`):
`401` without it, `404` while no token is configured, and `503` while the database does not answer.
Each figure has a `lane` label, `transactional` or `bulk` (Issue Emails):

| Gauge | Meaning | Rises when |
|---|---|---|
| `jarida_outbox_pending` | Messages not finished | there is a backlog |
| `jarida_outbox_retrying` | Pending messages with a failed attempt | the email service fails |
| `jarida_outbox_oldest_due_seconds` | How long the longest-due message has waited for a relay | no relay runs, or they are too slow |
| `jarida_outbox_oldest_pending_seconds` | The age of the oldest unfinished message | the email service is down |
| `jarida_outbox_dead` | Dead messages still kept | |
| `jarida_outbox_dead_last_hour` | Messages that died in the last hour | messages are being given up on |

The figures describe the whole deployment, so every instance answers the same: aggregate with
`max`, never `sum`. Alert on `dead_last_hour`, not `dead`, which stays up for the 30 days Dead
messages are kept. Each instance also logs a warning (`the outbox needs attention`) every minute a
figure is past its threshold in `outbox.alerts`.

## Configuration

Settings come from `configuration/base.yaml`, then `configuration/<APP_ENVIRONMENT>.yaml`, then
`APP_` environment variables, with `__` for nesting. [`base.yaml`](../../configuration/base.yaml)
describes every setting that has a default, those of the outbox, login and logging included. The
newsletter settings are:

| Setting | Default | Meaning |
|---|---|---|
| `newsletters.restore_window_days` | `30` | Days a Deleted Newsletter can be Restored. From 1 to 3650. Shortening it purges every Newsletter it newly covers at the next startup, for good. |
| `newsletters.purge_enabled` | `true` | Whether this instance runs the purge worker. Off on every instance, a Permanently Deleted Newsletter is purged only when its Name or Slug is claimed. |
| `storage.endpoint` | none (AWS S3) | URL of an S3-compatible store such as Ministack. |
| `storage.region` | `eu-west-1` | |
| `storage.bucket` | `jarida-media` | Bucket the images are stored in. |
| `storage.force_path_style` | `false` | `true` for Ministack and other stores addressed by path. |
| `storage.access_key_id` | none | Required. |
| `storage.secret_access_key` | none | Required. |
| `storage.cdn_base_url` | none | Required. Absolute `http(s)` URL without query or fragment that objects are served from; an image URL is this, a `/` and the object key. |
| `storage.upload_expiry_minutes` | `15` | How long a pre-signed upload stays valid. |
| `issues.platform_postal_address` | none | Printed in the footer of Issue Emails from Newsletters owned by staff. Without it, Sending those answers `409`. |
| `subscriptions.unsubscribe_secret_key` | none | Required. At least 32 bytes. Signs Unsubscribe Tokens. |
| `subscriptions.unsubscribe_url` | none | Required, with no default in `base.yaml`; startup fails without it. Absolute `http(s)` URL without a fragment (`https` is required in production): the page an unsubscribe link opens, with `?token=<token>` appended (`&token=` when the URL already has a query). |

`local.yaml` and `docker.yaml` point storage at the Ministack of `compose.yaml` (`make docker.up.d PROFILES=storage`),
which accepts the development credentials `test` / `test`. Production sets, and startup fails without:

```sh
APP_STORAGE__ACCESS_KEY_ID=...
APP_STORAGE__SECRET_ACCESS_KEY=...
APP_STORAGE__CDN_BASE_URL=https://cdn.example.com/media
# only for a non-AWS store:
APP_STORAGE__ENDPOINT=https://s3.internal:9000
APP_STORAGE__FORCE_PATH_STYLE=true
```

The Publisher settings are:

| Setting | Default | Meaning |
|---|---|---|
| `publishers.verification_expiry_hours` | `24` | How long a Verification Token can wait to be used. |
| `publishers.verification_url` | none | Required, with no default in `base.yaml`; startup fails without it. Absolute `http(s)` URL without a fragment (`https` is required in production): the page a verification link opens, with `?token=<token>` appended (`&token=` when the URL already has a query). |
| `publishers.verification_requests_per_period` | `3` | Verification requests (sign-ups and resends) allowed per address in a period. |
| `publishers.verification_request_period_minutes` | `60` | The length of that rolling period. |
| `publishers.sign_up_requests_per_ip` | `10` | Sign-ups and resends one client IP may make per window, across all addresses; at least 1. Per server instance. |
| `publishers.sign_up_ip_period_minutes` | `60` | The length of that window, from 1 to 1440. |
| `publishers.client_ip_header` | `none` | Where the per-IP limit reads the client IP: `none` (the TCP peer only), `x_forwarded_for` or `forwarded`. Name only a header your reverse proxies set. |
| `publishers.trusted_proxy_hops` | `1` | How many reverse proxies append to that header; the client IP is the entry this many from the right. At least 1. |
| `publishers.max_sign_up_clients` | `100000` | Clients (IPv4 addresses, IPv6 `/64`s) the per-IP limit tracks at once; at least 1. When all their windows are running, a new client gets `429`. |
| `publishers.max_unreviewed_newsletters` | `3` | Newsletters an unreviewed Publisher may own; at least 1. Every Newsletter they own that is not Permanently Deleted counts: Drafts, Published, Unpublished and Deleted ones still in their Restore Window. |
| `publishers.max_pending_sign_ups` | `32` | Sign-ups and resends carried out at once, across all addresses; at least 1. One that arrives while this many are running answers the same `202` and does nothing. |

`local.yaml` and `docker.yaml` set `verification_url` to a development address. Production sets
it, and startup fails if it is missing or is not `https`:

```sh
APP_PUBLISHERS__VERIFICATION_URL=https://example.com/verify-email
```

Production also sets the unsubscribe settings, and startup fails if either is missing or invalid:

```sh
APP_SUBSCRIPTIONS__UNSUBSCRIBE_SECRET_KEY=...   # at least 32 bytes, random
APP_SUBSCRIPTIONS__UNSUBSCRIBE_URL=https://example.com/unsubscribe
```

Rotating `unsubscribe_secret_key` invalidates every Unsubscribe link already sent: each answers
`404` until the Subscriber is sent a new one. `local.yaml` and `docker.yaml` carry a development key.

Production also sets the key that derives invite and verification tokens from outbox message ids,
and startup fails if it is missing or shorter than 32 bytes:

```sh
APP_OUTBOX__TOKEN_KEY=...   # at least 32 bytes, random
```

Rotating `outbox.token_key` invalidates every invite and verification link already sent.
`local.yaml` and `docker.yaml` carry a development key.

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

The local bucket's policy (`infra/ministack/init-storage.sh`) is broader: it covers every object, not
only `newsletters/*`. It is for development only.

## Command line

The server binary also creates the first Owner and resets passwords. It reads the same
configuration as the server (`APP_ENVIRONMENT` and `APP_` variables), connects as the same
database role, and records an Audit Event with the command line and `$USER` as Actor. With no
command, it serves the API.

In production the command line needs `APP_OUTBOX__TOKEN_KEY` set, as the server does, because Invite Tokens are derived with it.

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

Every change the application makes to `accounts`, `credentials`, `invites`, `newsletters`,
`newsletter_images`, `subscriptions`, `subscribers`, `publisher_profiles`, `verification_tokens` and
`issues` is stored with an Audit Event in the same transaction, and a trigger writes
a Change Record for every change to those tables (leaving out password and token hashes,
Subscribers' names and Email Addresses, and a Publisher's legal name), however it was made, and for any update or delete of an Audit Event. A Change Record with no Audit Event in its transaction was made
outside the application, for example with `psql`. List them as the owner role (not `jarida_app`,
which cannot read Change Records):

```sh
make db.audit.unmatched DATABASE_URL=postgres://<owner>:<password>@localhost:5432/jaridadb
```

Each row names the table, the operation, the changed row and the database role that made the
change (`db_user`).
