# Newsletters: design

Status: built. Local storage is now Ministack, not the MinIO described here.

Tracked in https://github.com/SanctumLabs/jarida/issues/14. Brief: `docs/superpowers/specs/2026-11-12-newsletters-brief.md` (everything decided there still holds unless this document says otherwise).

## Intent

Jarida has one implicit Newsletter. It is becoming a service that runs many: Admins create Newsletters, keep their details up to date, and delete them; readers pick a Newsletter on the frontend and subscribe to that one. Later projects add posts that go out to a Newsletter's subscribers, and publisher accounts so that anyone can run their own Newsletters. This project gives them the Newsletter to build on.

There is no traffic and no existing data: there are no Subscriptions today.

## Roadmap (agreed order)

1. **Newsletters** (this document).
2. **Unsubscribe and Removal** (https://github.com/SanctumLabs/jarida/issues/15).
3. **Posts and delivery**: posts under a Newsletter, published now or at a scheduled time, sent to Confirmed subscribers through the outbox (merges with https://github.com/SanctumLabs/jarida/issues/13). Nothing may be sent before Unsubscribe exists.
4. **Publisher accounts**: anyone signs up and runs their own Newsletters (overlaps https://github.com/SanctumLabs/jarida/issues/16).

## Goals

- Admins create a Newsletter with a name, a description and optional icon and banner images. The server generates its slug. A new Newsletter is a Draft: it is invisible to the public and accepts no Subscribes until an Admin publishes it.
- Any Admin (the Owner included) can edit, delete and restore any Newsletter. Each Newsletter records the Admin who created it.
- Editing the name, description or images never reaches subscribers, and every change is an Audit Event.
- Deleting a Newsletter hides it, refuses new Subscribes and Confirms for it, and leaves its Subscriptions dormant: unchanged, but receiving nothing.
- A deleted Newsletter can be restored for 30 days, with all its Subscriptions. After that the deletion is permanent and its name and slug are free for a new Newsletter.
- A public, paginated list of Newsletters for the frontend.
- Subscribing is to a specific Newsletter, `POST /api/v1/newsletters/{id}/subscriptions`. Current and Duplicate Subscription are per (Subscriber, Newsletter); each Subscription is confirmed on its own.
- Images are uploaded straight to object storage through pre-signed uploads and served through a CDN. Object storage sits behind an `infra` client interface, so S3, MinIO, GCS or another store can back it.
- Subscribers' own actions (Subscribe, Confirm) are audited too, so the change triggers on the subscription tables never report them as out-of-band.

## Non-goals

- Posts, scheduling and sending anything to subscribers (project 3).
- Reminder emails to the Admin who deleted a Newsletter. They are agreed, but they come with the outbox relay (https://github.com/SanctumLabs/jarida/issues/11). This project records who deleted the Newsletter and when, which is all the reminder needs.
- Ending Subscriptions of permanently deleted Newsletters. There is no ended Subscription state until project 2; until then they stay dormant.
- A background job of any kind. Permanent deletion is decided from the deletion time, when something needs to know (see "Permanent deletion").
- Per-Admin ownership of Newsletters (project 4).
- The CDN itself (CloudFront or similar). The API only needs its base URL.
- Cleaning up abandoned uploads in the bucket (an object-lifecycle rule in deployment, or later).

## Anti-goals (a failure even if it works)

- A deleted Newsletter's dormant Subscriptions receive anything, or anyone can newly subscribe to or confirm for a deleted Newsletter.
- A Draft Newsletter appears in any public response or accepts a Subscribe.
- Restoring a Newsletter after its 30 days, or a Newsletter that has been permanently deleted.
- A new Newsletter takes the name or slug of a deleted Newsletter that can still be restored.
- An image URL that changes content under the same URL (the CDN would keep serving the old image).
- The API accepts as an image an upload that is not a PNG, JPEG or WebP, or is over the size limit, because it trusted what the client declared.
- `domain` depends on an object-storage SDK, or callers of the storage client know which vendor is behind it.
- Any change to an audited table without its Audit Event in the same transaction (the rule from the Admin auth design).

## Constraints

Everything in AGENTS.md (layering, ports, value objects, error enums per operation, `ApiV1::scope` per service, `query!` with committed `.sqlx/`, migrations append-only with explicit grants to `jarida_app`, Conventional Commits, `CONTEXT.md` updated in the same change), and the Admin auth design's audit rules: every write to an audited table carries an Audit Event in the same transaction, recorded first, with `jarida.actor` set.

## Domain language (update `CONTEXT.md`)

- **Newsletter** (redefined): a publication people subscribe to receive. There are many. It has a Newsletter Name, a Description, a Slug, and optionally an Icon and a Banner. _Avoid_: list, mailing list, publication, channel.
- **Newsletter Name**: unique among Newsletters that are not permanently deleted, ignoring letter case.
- **Slug**: the URL-friendly form of the Newsletter Name, made once when the Newsletter is created and never changed, even when it is renamed. Unique on the same terms as the name. Public URLs use the Newsletter's id; the Slug is for the frontend's own use.
- **Newsletter Status**: **Draft** (created, being prepared, invisible to the public), **Published** (listed publicly and open to Subscribes) or **Deleted**. A Deleted Newsletter is either restorable or **Permanently Deleted** (see below). _Avoid_: active, live, archived.
- **Publish**: an Admin making a Draft Newsletter Published. It happens once; there is no unpublishing (see "Calls made by the designer").
- **Restore Window**: how long a Deleted Newsletter can be restored, counted from its deletion. Configurable; default 30 days.
- **Restore**: an Admin bringing a Deleted Newsletter back within its Restore Window. Its Subscriptions return with it.
- **Permanently Deleted**: a Deleted Newsletter whose Restore Window has passed. It cannot be restored, and its name and Slug are free.
- **Dormant Subscription**: a Subscription to a Deleted Newsletter. Its Subscription Status is unchanged and it receives nothing.
- **Newsletter Image**: the **Icon** or the **Banner** of a Newsletter.
- **Admin** (updated): runs the Newsletters (plural).
- **Subscription** (updated): a Subscriber's standing request to receive one Newsletter. Current Subscription and Duplicate Subscription are per Newsletter: a Subscriber has at most one Current Subscription to each Newsletter.
- **Subscriber Name** (updated): the name a Subscriber gave the first time they subscribed. Subscribing again never changes it.
- **Confirmed** (updated): the Subscriber agreed, from their inbox, to receive this Newsletter.
- **Actor** (updated): an Account, the CLI, or a **Subscriber** acting through Subscribe or Confirm.

## Data model

### `newsletters`

- `id uuid` PK
- `name text NOT NULL`, `slug text NOT NULL`, `description text NOT NULL`
- `created_by uuid NOT NULL REFERENCES accounts(id)`
- `status text NOT NULL CHECK (status IN ('draft','published','deleted','purged'))`
- `published_at timestamptz NULL`, `published_by uuid NULL REFERENCES accounts(id)`: set when Published and kept after that, including while Deleted. Restore uses them to tell a deleted Draft from a deleted Published Newsletter.
- `deleted_at timestamptz NULL`, `deleted_by uuid NULL REFERENCES accounts(id)`: set when Deleted, cleared when Restored. A CHECK keeps them set exactly when the status is `deleted` or `purged`.
- `created_at`, `updated_at`
- Unique index on `lower(name)` and a unique index on `slug`, both `WHERE status <> 'purged'`.

`purged` is a storage detail, not a domain status. It records that a Deleted Newsletter's Restore Window was seen to have passed, so that the unique indexes stop reserving its name and slug. See "Permanent deletion".

### `newsletter_images`

- `id uuid` PK, `newsletter_id uuid NOT NULL REFERENCES newsletters(id)`
- `kind text NOT NULL CHECK (kind IN ('icon','banner'))`
- `object_key text NOT NULL UNIQUE`
- `status text NOT NULL CHECK (status IN ('pending','current','replaced'))`
- `content_type text NULL`, `size_bytes bigint NULL`: set when the upload is confirmed.
- `created_at`, `confirmed_at NULL`
- Unique `(newsletter_id, kind) WHERE status = 'current'`: at most one current Icon and one current Banner.

### `subscriptions` (changed)

- New `newsletter_id uuid NOT NULL REFERENCES newsletters(id)`. There are no existing rows. The migration fails with a clear message if it finds any, rather than inventing a Newsletter for them.
- `subscriptions_one_confirmed_per_subscriber_idx` becomes unique `(subscriber_id, newsletter_id) WHERE status = 'confirmed'`.
- `subscriptions_subscriber_id_subscribed_at_idx` becomes `(subscriber_id, newsletter_id, subscribed_at DESC)`.

### `audit_events` (changed)

- `actor_kind` CHECK gains `'subscriber'`; new `actor_subscriber_id uuid NULL REFERENCES subscribers(id)`, set when `actor_kind = 'subscriber'`. Add it to the runtime role's column-level INSERT grant.

### Change-record triggers (new)

- `newsletters` and `newsletter_images`: `record_change()` with no exclusions.
- `subscriptions`: `record_change()` with no exclusions.
- `subscribers`: `record_change('name', 'email')` (personal data stays out of Change Records).
- `subscription_tokens`: not audited. The tokens are stored in plaintext today, so a trigger would copy secrets into Change Records.

Grants follow AGENTS.md: only the privileges the code uses, per table.

## Behaviour

### Permissions

A new permission in the one place roles map to permissions, `Role::can_manage_newsletters()`, true for Owner and Admin. Every operation below except the public ones requires it.

### Creating

`POST /api/v1/admin/newsletters` `{name, description}` → `201` with the Newsletter, in Draft.

- `NewsletterName` and `Description` value objects. My call: name 1–100 characters, description up to 2 000 characters, both trimmed and non-empty, using the existing `SafeString` rules.
- The Slug is generated from the name: lowercase, ASCII, words joined by `-`, non-ASCII letters transliterated or dropped. If another live or restorable Newsletter holds that Slug, append `-2`, `-3` and so on. Different names can produce the same Slug ("Rust!" and "Rust?").
- A name taken by a live or restorable Newsletter is `409`. A name held only by a Newsletter past its Restore Window is free (see "Permanent deletion").
- Audit Event `newsletter.created`, actor the Admin.

### Publishing

`POST /api/v1/admin/newsletters/{id}/publish` → `200` with the Newsletter.

- A Draft becomes Published, recording `published_at` and `published_by`. Audit Event `newsletter.published`. From then on it is in the public list and accepts Subscribes.
- Publishing a Published Newsletter changes nothing and writes no Audit Event (`200`).
- Publishing a Deleted Newsletter is `409` ("restore it first").
- Publishing needs nothing beyond what creating already requires: images are optional.

### Editing

`PATCH /api/v1/admin/newsletters/{id}` with any of `{name, description}` → `200`. Drafts and Published Newsletters can both be edited, and so can their images.

- Renaming checks name uniqueness as creating does. The Slug never changes.
- Editing a Deleted Newsletter is refused (`409`, "restore it first").
- Audit Event `newsletter.updated`. Details name the changed fields, with old and new name when renamed. Names and descriptions are not secret.

### Images

Icon and Banner are attached the same way:

1. `POST /api/v1/admin/newsletters/{id}/images/{icon|banner}/uploads` `{content_type, size_bytes}` → `201` `{object_key, url, method: "PUT", headers, expires_at}`.
   - The client declares the type and size first. The server refuses a type other than `image/png`, `image/jpeg` or `image/webp`, or a size over 1 MB for an Icon or 5 MB for a Banner.
   - It generates a fresh key, for example `newsletters/<id>/<kind>/<uuid>`, and issues a pre-signed PUT whose signature covers that exact key, `Content-Type` and `Content-Length`, so the store rejects an upload with any other type or size. The upload expires after 15 minutes (configurable). (Revised from a pre-signed POST during planning: the AWS SDK for Rust presigns requests but has no POST-policy builder, and signed headers give the same guarantee portably.)
   - It records the key as `pending`.
2. The client uploads straight to the store.
3. `POST /api/v1/admin/newsletters/{id}/images/{icon|banner}` `{object_key}` → `200` with the Newsletter. This confirms the upload. The server:
   - checks the key is a pending upload of this kind for this Newsletter;
   - reads the object's metadata (it exists; the size is within the limit);
   - reads its first bytes and checks they are really a PNG, JPEG or WebP, because the declared content type is only the client's word;
   - marks it `current`, marking any previous `current` image of that kind `replaced`;
   - writes Audit Event `newsletter.image_changed` (detail: kind).
   - It deletes the replaced object from the store after the transaction commits. If that delete fails, the error is logged; the object is left as an orphan and the request still succeeds.
4. `DELETE /api/v1/admin/newsletters/{id}/images/{icon|banner}` removes the current image the same way (`newsletter.image_removed`).

A confirmation that fails a check is `400`, with the reason, and the object is deleted from the store.

Image URLs in every response are `<storage.cdn_base_url>/<object_key>`. Keys are never reused, so a replaced image always gets a new URL.

### Deleting

`DELETE /api/v1/admin/newsletters/{id}` → `200` with the Newsletter, including `restorable_until`.

- A Draft or a Published Newsletter can be deleted. Its status becomes Deleted, recording `deleted_at` and `deleted_by`. Audit Event `newsletter.deleted`.
- Subscriptions are not touched. A deleted Draft has none, because Drafts never accept Subscribes.
- Deleting a Deleted Newsletter is `409`.

### Restoring

`POST /api/v1/admin/newsletters/{id}/restore` → `200`.

- Allowed only while `now < deleted_at + Restore Window`. After that it is `410 Gone`, "this Newsletter was permanently deleted".
- It returns to the status it had before deletion: Published if `published_at` is set, Draft otherwise. `deleted_at` and `deleted_by` are cleared. Audit Event `newsletter.restored`. A restored Published Newsletter's Subscriptions are live again, exactly as they were.

### Permanent deletion

No job runs. A Deleted Newsletter is Permanently Deleted as soon as its Restore Window has passed, and the code works this out from `deleted_at` wherever it matters:

- Restore refuses it.
- Listing shows it as permanently deleted.
- Creating or renaming to its name, or generating its Slug, may take it. In the same transaction that claims the name, the datastore sets the old row's status to `purged`, so that the unique indexes release it, then inserts or updates the claiming Newsletter. That write to `newsletters` carries its own Audit Event (`newsletter.purged`, actor the Admin whose claim triggered it), so it is never reported as out-of-band.

### Public reading

- `GET /api/v1/newsletters?page=&per_page=` → Published Newsletters, most recently published first, each with `id, name, slug, description, icon_url, banner_url`. My call: `per_page` defaults to 20, maximum 100.
- `GET /api/v1/newsletters/{id}` → one Published Newsletter; `404` for a Draft, a Deleted or an unknown one (the public cannot tell them apart).

### Admin reading

- `GET /api/v1/admin/newsletters` lists every Newsletter that is not purged, Drafts included, with its status, and for Deleted ones `deleted_at`, `deleted_by` and `restorable_until`.
- `GET /api/v1/admin/newsletters/{id}` returns one, in any status but purged.

### Subscribing (changed)

- `POST /api/v1/newsletters/{id}/subscriptions` `{name, email}` replaces `POST /api/v1/subscriptions`. Only a Published Newsletter accepts it; a Draft, Deleted or unknown Newsletter is `404`.
- Everything that today looks at "the Subscriber's latest Subscription" looks at the latest Subscription *to this Newsletter*: the Duplicate check, the resend-or-new decision, `find_latest_subscription`, and the `expected_latest` guard in `insert_subscription` / `renew_confirmation_request`. This fixes the breakages listed in the brief.
- **The first Subscriber Name given wins.** Subscribe never renames an existing Subscriber; `Subscription::change_subscriber_name`, the rename in `try_subscribe` and the name update in `save_subscriber` go away. This also stops an unconfirmed Subscribe from renaming someone's Confirmed Subscriptions.
- The Confirmation Request Limit stays per email address, across every Newsletter, with the default unchanged.
- The Confirmation Request email names the Newsletter: `EmailSenderPort::send_confirmation_request` receives the Newsletter's name, and both senders put it in the subject and body.
- Audit Events: `subscription.requested` (a new Pending Subscription, or a resend, with detail `resend=true`) and `subscription.confirmed`, actor the Subscriber. They are written in the same transaction as the Subscribe and Confirm writes, which now set `jarida.actor` to `subscriber:<id>`.

### Confirming (changed)

- `GET /api/v1/subscriptions/confirm?token=` is unchanged. The token identifies the Subscription and therefore its Newsletter.
- If that Newsletter is Deleted, Confirm is refused with a new `ConfirmError::NewsletterDeleted` → `410 Gone`, "this Newsletter is no longer available", and the Subscription stays Pending. If the Newsletter is later restored, the same link works again while the Subscription is within its Confirmation Window.

## Object storage

### `infra/clients/object_storage/`

A vendor-neutral client interface, used the way `HttpClient` is: built and configured in `app/`, handed to outbound adapters. It depends on nothing in `domain`, `inbound` or `outbound`.

- `presign_put(key, content_type, content_length, expires_in) -> PresignedRequest{url, method, headers}`
- `head(key) -> Option<ObjectMeta{size_bytes, content_type}>`
- `read_prefix(key, bytes) -> Vec<u8>` (a ranged GET, used to check magic bytes)
- `delete(key)`

The first implementation speaks the S3 API, which covers AWS S3, MinIO and Cloudflare R2. GCS would be another implementation behind the same interface. Errors map to one `ObjectStorageError` with no vendor types in it. Secrets never appear in `Debug` output, logs or errors (the `Auth` pattern in `infra/clients/http/auth.rs`).

### Domain port and adapter

- `domain/newsletter/ports/newsletter_images.rs` (name left to the builder): domain operations such as "issue an upload for this Newsletter's Icon", "inspect an uploaded image", "delete an image". It speaks in domain types (`NewsletterId`, `ImageKind`, `ObjectKey`), not storage ones.
- `outbound/storage/` implements it on top of the `infra` client. It owns the key layout, the size and type limits it passes as conditions, and the magic-byte check.

### Configuration (`storage` section, new struct under `app/config/`)

- `endpoint` (empty for AWS; MinIO's URL locally), `region`, `bucket`, `force_path_style` (true for MinIO)
- `access_key_id` and `secret_access_key`: from `APP_STORAGE__ACCESS_KEY_ID` and `APP_STORAGE__SECRET_ACCESS_KEY`. There is no default in `base.yaml` or `production.yaml`; `local.yaml` and `docker.yaml` carry MinIO's development credentials.
- `cdn_base_url`: MinIO's public bucket URL locally.
- `upload_expiry_minutes` (default 15)
- `newsletters.restore_window_days` (default 30) goes in a new `newsletters` section.

### Local and test

- `compose.yaml` gains MinIO and a one-shot step that creates the bucket and makes it publicly readable. Public reads are the local stand-in for the CDN.
- Integration tests start MinIO through testcontainers (`testcontainers-modules` has a `minio` feature), next to Postgres.

## Testing

Per AGENTS.md:

- **Unit tests:**
  - value objects: name, description, slug generation (ASCII, collisions, non-ASCII);
  - the Restore Window arithmetic at its boundary;
  - the Newsletter entity's transitions: publish (and publishing twice), delete from Draft and from Published, restore back to the right status, refused restore, edit while deleted.
- **Domain service, with in-memory fakes for the datastore and image ports:**
  - permissions;
  - each operation's Audit Event;
  - the name-claim rule (refused while restorable, purged after);
  - the subscription changes: per-Newsletter Duplicate, resend picks this Newsletter's Subscription, first name wins, limit across Newsletters, Confirm refused when the Newsletter is Deleted.
- **Handler tests:** status codes and the public/admin split.
- **Integration tests, Postgres and MinIO:**
  - the migration's indexes;
  - the purge-on-claim transaction;
  - a pre-signed PUT that MinIO accepts and one it refuses (a different length than signed);
  - magic-byte rejection;
  - no unmatched Change Records after a full Newsletter and Subscribe flow;
  - two Newsletters subscribed with the same email, with the breakages from the brief as regression tests.

## Left to the builder

- (Decided in the plan: `aws-sdk-s3`, presigning PUT with signed `Content-Type` and `Content-Length`.)
- Exact DTO shapes and error-enum variants, within the conventions.
- The image port's name and module layout.
- Where the Slug's transliteration comes from: a small table or a crate.

## Calls made by the designer (check these)

- No unpublish. A Published Newsletter goes back to private only by being deleted; restoring it brings it back Published, with its Subscriptions. An unpublish would have to decide what happens to its Subscriptions, which deletion already answers.
- Publishing an already Published Newsletter is a successful no-op rather than an error, so a retried request is safe.

- `purged` is a stored status, set lazily when a name or Slug is claimed, so that Postgres unique indexes can enforce "reserved while restorable". A purely time-based check cannot go in an index.
- A Confirm for a Deleted Newsletter is refused (`410`) and works again after a Restore.
- Public reads of a Deleted Newsletter return `404`, the same as an unknown id.
- Editing a Deleted Newsletter is refused, so a restore brings back exactly what was deleted.
- Subscriber actions get their own Actor kind and an `actor_subscriber_id` column, rather than reusing `actor_detail`.
- `subscription_tokens` stays unaudited because its tokens are plaintext.
- Image limits: PNG, JPEG or WebP; Icon ≤ 1 MB, Banner ≤ 5 MB; magic bytes checked server-side; SVG excluded (it can carry scripts).
- Name and description lengths: 1–100 and 1–2 000 characters.
- The public list is newest first, paginated at 20 by default, 100 at most.

## Follow-ups to record elsewhere

- https://github.com/SanctumLabs/jarida/issues/11: deletion reminders to `deleted_by`, counting down to `deleted_at + Restore Window`.
- https://github.com/SanctumLabs/jarida/issues/15: end the Subscriptions of Permanently Deleted Newsletters once Subscriptions can end.
- Posts and delivery (project 3): no post of a Deleted Newsletter is ever sent; a scheduled post is checked against the Newsletter's status when it is due, not only when it is scheduled.
