# Newsletters Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Admins create Draft Newsletters, publish, edit, delete and restore them, and attach images through object storage; readers list Published Newsletters and subscribe to one by id; subscribers' actions are audited.

**Architecture:** The `newsletter` bounded context gains a `Newsletter` entity, a `NewsletterService` behind a `NewsletterServicePort`, a `NewsletterDatastorePort` (Postgres adapter) and a `NewsletterImagesPort` (adapter over a vendor-neutral `ObjectStorage` client in `infra`). Subscriptions gain a `newsletter_id`; every "latest Subscription" rule becomes per Newsletter. Subscribe and Confirm write Audit Events with a new `Actor::Subscriber`.

**Tech Stack:** Rust 2024, actix-web 4, sqlx 0.9 (Postgres 17), `aws-sdk-s3` (S3 API; MinIO locally), testcontainers (`postgres`, `minio`), existing audit trail from the Admin auth project.

**Spec:** `docs/superpowers/specs/2026-11-14-newsletters-design.md`

## Global Constraints

- `domain/` depends only on std, `chrono`, `uuid`, `thiserror`, `anyhow` and validation crates. No `aws-sdk-*`, sqlx or actix in `domain/`; no vendor types in the `infra` object-storage interface.
- Newsletter Status: `Draft`, `Published`, `Deleted`. Storage adds `purged`; `purged` never appears in the domain.
- Restore Window: `newsletters.restore_window_days`, default 30. Restorable while `now < deleted_at + window`; at or after it, Permanently Deleted.
- Name: 1–100 characters, unique among non-purged Newsletters ignoring letter case; description 1–2 000 characters; both trimmed, `SafeString` character rules.
- Slug: lowercase ASCII, words joined by `-`, generated once at creation, never changed; collisions get `-2`, `-3`, …; a name with no ASCII letters or digits falls back to `newsletter`.
- Images: `image/png`, `image/jpeg`, `image/webp` only; Icon ≤ 1 048 576 bytes, Banner ≤ 5 242 880 bytes; magic bytes checked server-side; keys `newsletters/<newsletter id>/<icon|banner>/<uuid>`, never reused; URL `<storage.cdn_base_url>/<key>`; upload expiry `storage.upload_expiry_minutes`, default 15.
- Public URLs identify a Newsletter by id. Public reads and Subscribe see only Published Newsletters; anything else is `404`.
- Confirm for a Deleted Newsletter: `410`, Subscription stays Pending.
- First Subscriber Name wins: Subscribe never renames a Subscriber.
- Every write to an audited table (`newsletters`, `newsletter_images`, `subscriptions`, `subscribers`, plus the existing ones) carries an Audit Event in the same transaction, recorded first (existing `outbound/datastore/audit.rs::record`).
- Migrations are new files with explicit grants to `jarida_app`; after any `query!` change run `make db.prepare` and commit `.sqlx/`. Conventional Commits; `make ci.check` green before each task's last commit.

## Review Focus

- **Names that differ only in case or surrounding space** (`"Weekly Rust"` vs `" weekly rust "`) collide: `409`, and the stored name is the trimmed one. Pinned in Tasks 1 and 4.
- **Names with no ASCII at all** (`"日本語ニュース"`) still produce a usable Slug (`newsletter`, then `newsletter-2`). Pinned in Task 1.
- **The Restore Window boundary**: restoring exactly at `deleted_at + 30 days` is refused; one second earlier works. Pinned in Task 1.
- **An upload that lies about its size or type** (declares 1 000 bytes, sends 2 000; declares PNG, sends HTML): the store refuses the size; confirming the type mismatch is `400` and the object is deleted. Pinned in Tasks 5 and 6.
- **A Subscribe racing a delete**: after the delete commits, no Pending Subscription to that Newsletter is ever stored. Pinned in Task 7.

---

## Decisions this plan makes beyond the spec

- **Pre-signed PUT, not POST.** The AWS SDK for Rust presigns requests but has no POST-policy builder. A PUT presigned with `Content-Type` and `Content-Length` as signed headers gives the same guarantee: the client declares type and size when asking for the upload, the API checks them against the limits, and the store rejects any request whose headers differ. GCS signed URLs support the same, so the interface stays portable. The upload response is `{object_key, url, method: "PUT", headers, expires_at}`.
- **The datastore picks the Slug suffix** under its lock (first free of `base`, `base-2`, …) and returns the stored Slug. The domain computes `base`.
- **Newsletter writes are guarded by the status the caller read** (`read_status`), like `save_invite`: a mismatch is `StatusChanged` and the service re-reads once.
- **The newsletter service takes the access context's `AuthenticatedAccount`** for permission checks and actors. The newsletter context depends on that one published DTO, as admin handlers already do.
- **Subscription datastore checks the Newsletter under lock**: `insert_subscription` and `renew_confirmation_request` lock the Newsletter row `FOR SHARE` and refuse unless it is Published; `update_subscription_status` refuses if it is Deleted. Deleting takes `FOR NO KEY UPDATE` on the Newsletter row, so the two serialise.
- **Starting an upload is audited** (`newsletter.image_upload_started`) because it writes a `pending` row to an audited table.
- **A failed image confirmation writes nothing to the database**: the object is deleted from the store and the `pending` row simply expires.
- `per_page` outside 1–100 is `400`.

## File structure

```
migrations/<ts>_create_newsletters.sql                      Task 4
migrations/<ts>_subscriptions_belong_to_newsletters.sql     Task 7
migrations/<ts>_audit_subscriber_actions.sql                Task 8
src/lib/domain/shared/ids.rs                                Task 1 (SubscriberId, NewsletterId move here)
src/lib/domain/audit/actor.rs                               Task 1 (Actor::Subscriber)
src/lib/domain/audit/audit_event.rs                         Tasks 1, 8 (new actions, Resource::newsletter/subscription)
src/lib/domain/access/values/role.rs                        Task 1
src/lib/domain/newsletter/values/{newsletter_name,description,slug,newsletter_status,
    restore_window,image_kind,image_content_type,image_size,object_key}.rs   Task 1
src/lib/domain/newsletter/entities/newsletter.rs            Task 1
src/lib/domain/newsletter/ports/{newsletter_datastore,newsletter_images,newsletter_service}.rs  Tasks 2, 3
src/lib/domain/newsletter/ports/dto/newsletter.rs           Tasks 2, 3
src/lib/domain/newsletter/newsletter_service.rs (+ #[cfg(test)] fakes)   Tasks 2, 3
src/lib/domain/newsletter/{service.rs, ports/subscription_datastore.rs, ports/email_sender.rs,
    entities/subscription.rs, ports/dto/*}                  Tasks 7, 8
src/lib/outbound/datastore/newsletter_datastore.rs          Task 4
src/lib/outbound/datastore/subscription_datastore.rs        Tasks 7, 8
src/lib/infra/clients/object_storage/{mod,client,s3,error}.rs   Task 5
src/lib/outbound/storage/{mod,newsletter_images}.rs         Task 6
src/lib/outbound/email/*                                    Task 7
src/lib/app/config/{storage_settings,newsletter_settings}.rs    Tasks 5, 11
src/lib/inbound/http/newsletters/**                         Task 9 (public list/get + subscribe moved here)
src/lib/inbound/http/admin/newsletters/**                   Task 10
src/lib/inbound/http/{api.rs, test_support.rs}              Tasks 9, 10
src/lib/app/application.rs                                  Task 11
compose.yaml, configuration/*.yaml, .env.example            Tasks 5, 11
tests/conf/{test_app.rs, test_storage.rs}                   Tasks 5, 11
tests/inbound/http/{newsletter_datastore,object_storage,newsletter_images,
    subscription_datastore,newsletters}.rs                  Tasks 4–8, 11
CONTEXT.md, docs/api/README.md                              Tasks 1, 11
```

---

### Task 1: Newsletter values, entity, actor and permission

**Files:** values and entity as listed; `src/lib/domain/shared/ids.rs`, `src/lib/domain/newsletter/entities/id.rs` (re-export), `src/lib/domain/audit/{actor,audit_event}.rs`, `src/lib/domain/access/values/role.rs`, `CONTEXT.md`.

**Interfaces:**
- Produces in `domain::shared::ids`: `define_id!(SubscriberId)` (moved; `newsletter::entities::id` re-exports it), `define_id!(NewsletterId)`.
- Produces in `domain::audit`: `Actor::Subscriber(SubscriberId)` (`kind()` = `"subscriber"`, `as_setting()` = `"subscriber:<uuid>"`, `subscriber_id() -> Option<&SubscriberId>`); `AuditAction::{NewsletterCreated, NewsletterUpdated, NewsletterPublished, NewsletterDeleted, NewsletterRestored, NewsletterPurged, NewsletterImageUploadStarted, NewsletterImageChanged, NewsletterImageRemoved}` with `as_str()` = `newsletter.created`, `newsletter.updated`, `newsletter.published`, `newsletter.deleted`, `newsletter.restored`, `newsletter.purged`, `newsletter.image_upload_started`, `newsletter.image_changed`, `newsletter.image_removed`; `Resource::newsletter(&NewsletterId)`.
- Produces `Role::can_manage_newsletters(&self) -> bool` (true for Owner and Admin).
- Produces in `domain::newsletter::values`:
  - `NewsletterName::new(&str) -> Result<_, NewsletterNameError>`; `fn key(&self) -> String` (lowercased, for uniqueness).
  - `Description::new(&str) -> Result<_, DescriptionError>`.
  - `Slug::from_name(&NewsletterName) -> Slug`, `Slug::new(&str) -> Result<_, SlugError>` (restoring from storage), `fn with_suffix(&self, n: u32) -> Slug`.
  - `NewsletterStatus { Draft, Published, Deleted }` with `as_str`/`TryFrom<&str>`.
  - `RestoreWindow::from_days(u32) -> Result<_, RestoreWindowError>`, `fn closes_at(&self, deleted_at: &DateTime<Utc>) -> DateTime<Utc>`.
  - `ImageKind { Icon, Banner }` with `as_str`, `TryFrom<&str>`, `fn max_bytes(&self) -> u64` (1 048 576 / 5 242 880).
  - `ImageContentType { Png, Jpeg, Webp }` with `TryFrom<&str>` (`image/png`, `image/jpeg`, `image/webp`), `as_str`, `fn from_magic_bytes(&[u8]) -> Option<Self>`.
  - `ImageSize::new(kind: ImageKind, bytes: u64) -> Result<_, ImageSizeError>` (1 ≤ bytes ≤ `kind.max_bytes()`).
  - `ObjectKey::new(String) -> Result<_, ObjectKeyError>`, `as_ref`.
- Produces `entities::newsletter::Newsletter` with fields `id, name, slug, description, created_by: AccountId, status, published: Option<Stamp>, deleted: Option<Stamp>, icon: Option<ObjectKey>, banner: Option<ObjectKey>`; `Stamp { at: DateTime<Utc>, by: AccountId }`:
  - `Newsletter::draft(name, slug, description, created_by) -> Self`, `Newsletter::restore_from_storage(...)`.
  - `publish(&mut self, by: AccountId, now) -> Result<Publication, NewsletterDeleted>` where `Publication { Published, AlreadyPublished }`.
  - `rename(&mut self, NewsletterName) -> Result<(), NewsletterDeleted>`, `describe(&mut self, Description) -> Result<(), NewsletterDeleted>`.
  - `delete(&mut self, by: AccountId, now) -> Result<(), AlreadyDeleted>`.
  - `restore(&mut self, now, &RestoreWindow) -> Result<(), RestoreRefused>` with `RestoreRefused { NotDeleted, PermanentlyDeleted }`; back to `Published` if `published` is set, else `Draft`; clears `deleted`.
  - `is_permanently_deleted(&self, now, &RestoreWindow) -> bool`, `restorable_until(&self, &RestoreWindow) -> Option<DateTime<Utc>>`.
  - `set_image(&mut self, ImageKind, Option<ObjectKey>) -> Result<Option<ObjectKey>, NewsletterDeleted>` (returns the replaced key).

- [ ] **Step 1: Write failing tests** in each file:
  - name: `names_are_trimmed`, `a_101_character_name_is_refused`, `names_differing_only_in_case_share_a_key` *(Review Focus)*.
  - description: `two_thousand_characters_is_allowed`, `two_thousand_and_one_is_refused`, `blank_is_refused`.
  - slug: `weekly_rust_digest_becomes_weekly-rust-digest`, `punctuation_and_repeated_spaces_collapse` (`"Rust!!  &  Go?"` → `rust-go`), `non_ascii_only_falls_back_to_newsletter` (`"日本語ニュース"` → `newsletter`) *(Review Focus)*, `suffixes_append_a_number` (`rust` → `rust-2`), `malformed_stored_slugs_are_refused`.
  - restore window: `zero_days_is_refused`, `closes_thirty_days_after_deletion`.
  - images: `only_png_jpeg_and_webp_are_accepted`, `magic_bytes_identify_each_type` (PNG `89 50 4E 47 0D 0A 1A 0A`, JPEG `FF D8 FF`, WebP `RIFF????WEBP`), `html_is_not_an_image`, `an_icon_over_one_mebibyte_is_refused`, `a_banner_of_five_mebibytes_is_allowed`, `zero_bytes_is_refused`.
  - entity: `a_new_newsletter_is_a_draft`, `publishing_twice_reports_already_published`, `a_deleted_newsletter_cannot_be_published_renamed_or_given_an_image`, `deleting_twice_is_refused`, `restoring_a_published_newsletter_returns_it_published`, `restoring_a_draft_returns_it_a_draft`, `restoring_at_the_window_boundary_is_refused_one_second_before_is_allowed` *(Review Focus)*, `restoring_a_live_newsletter_is_not_deleted`, `setting_an_image_returns_the_replaced_key`.
  - actor/role/audit: `subscriber_actor_setting_names_the_kind_and_id`, `admins_and_owners_manage_newsletters`, the nine new action strings.
- [ ] **Step 2: Run** `SQLX_OFFLINE=true cargo test --lib newsletter`; fails (types missing).
- [ ] **Step 3: Implement.** Moving `SubscriberId` keeps every existing path compiling through the re-export.
- [ ] **Step 4: Run** `SQLX_OFFLINE=true make test.unit`; passes.
- [ ] **Step 5: CONTEXT.md**: apply the spec's "Domain language" section (Newsletter redefined; Newsletter Name, Slug, Newsletter Status, Publish, Restore Window, Restore, Permanently Deleted, Dormant Subscription, Newsletter Image; Admin, Subscription, Subscriber Name, Confirmed, Actor updated; Current/Duplicate Subscription per Newsletter).
- [ ] **Step 6: Commit** `feat(domain, newsletter): add the Newsletter entity and its values`.

---

### Task 2: Newsletter lifecycle service

**Files:** `src/lib/domain/newsletter/ports/{newsletter_datastore.rs, newsletter_service.rs, dto/newsletter.rs}`, `src/lib/domain/newsletter/newsletter_service.rs`.

**Interfaces:**
- Consumes Task 1; `domain::access::ports::dto::authenticated_account::AuthenticatedAccount` (`account.role()`, `actor()`).
- Produces `NewsletterDatastorePort` (all `impl Future<...> + Send`; writes take `&AuditEvent`, persist it first in the same transaction):
  - `insert(&Newsletter, purgeable_before: DateTime<Utc>, &AuditEvent) -> Result<Slug, SaveNewsletterError>`: MUST, under a lock, mark `purged` (writing a `newsletter.purged` Audit Event with the same actor) every Deleted Newsletter with `deleted_at < purgeable_before` whose name key or Slug collides, then store the Newsletter with the first free of `slug`, `slug-2`, … and return it. `SaveNewsletterError { NameTaken, Unknown(anyhow) }`.
  - `update(&Newsletter, read_status: NewsletterStatus, purgeable_before, &AuditEvent) -> Result<(), UpdateNewsletterStoreError>`: refuses `StatusChanged` unless the stored status equals `read_status`; `NameTaken` on a rename collision after purging as above. `UpdateNewsletterStoreError { NameTaken, StatusChanged, Unknown }`.
  - `find(&NewsletterId) -> Option<Newsletter>` (never a purged one).
  - `list_published(page: Page) -> Vec<Newsletter>` (most recently published first); `list_for_admins() -> Vec<Newsletter>` (non-purged, newest first). `Page { number: u32 (≥1), per_page: u32 (1..=100) }` with `Page::new(u32, u32) -> Result<_, PageError>`.
- Produces `NewsletterServicePort` (implemented by `NewsletterService<D, I>`; `I` arrives in Task 3, so in this task `NewsletterService<D>` and Task 3 adds the parameter):
  - `create(&AuthenticatedAccount, CreateNewsletter{name, description}) -> Result<Newsletter, CreateNewsletterError{Forbidden, NameTaken, Unknown}>`
  - `update(&AuthenticatedAccount, &NewsletterId, UpdateNewsletter{name: Option, description: Option}) -> Result<Newsletter, UpdateNewsletterError{Forbidden, NotFound, NameTaken, Deleted, Unknown}>`
  - `publish(&AuthenticatedAccount, &NewsletterId) -> Result<Newsletter, PublishNewsletterError{Forbidden, NotFound, Deleted, Unknown}>`
  - `delete(&AuthenticatedAccount, &NewsletterId) -> Result<Newsletter, DeleteNewsletterError{Forbidden, NotFound, AlreadyDeleted, Unknown}>`
  - `restore(&AuthenticatedAccount, &NewsletterId) -> Result<Newsletter, RestoreNewsletterError{Forbidden, NotFound, NotDeleted, PermanentlyDeleted, Unknown}>`
  - `list_for_admins(&AuthenticatedAccount) -> Result<Vec<Newsletter>, ListNewslettersError{Forbidden, Unknown}>`; `get_for_admins(&AuthenticatedAccount, &NewsletterId) -> Result<Newsletter, GetNewsletterError{Forbidden, NotFound, Unknown}>`
  - `list_published(Page) -> Result<Vec<Newsletter>, anyhow::Error>`; `get_published(&NewsletterId) -> Result<Option<Newsletter>, anyhow::Error>`
  - `restore_window(&self) -> &RestoreWindow` (handlers show `restorable_until`).
  - `NewsletterService::new(datastore, restore_window: RestoreWindow)`.
- Permission checks come first in every admin operation; a `StatusChanged` refusal re-reads once and decides from the new state.

- [ ] **Step 1: Write the fake** `InMemoryNewsletterDatastore` in `newsletter_service.rs` `#[cfg(test)]`, honouring the port contract (purge-on-claim, suffixing, status guard, audit list), with a hook `before_next_update(Newsletter)` that commits a competing write.
- [ ] **Step 2: Write failing tests:** `an_admin_creates_a_draft_with_an_audit_event`; `a_taken_name_is_name_taken_regardless_of_case`; `a_name_held_by_a_restorable_deleted_newsletter_is_taken`; `a_name_held_past_the_window_is_freed_and_the_old_newsletter_purged` (audit has `newsletter.purged` then `newsletter.created`); `slugs_collide_into_a_suffix`; `publishing_makes_it_public_once` (second publish writes no audit); `publishing_a_deleted_newsletter_is_deleted`; `renaming_keeps_the_slug`; `editing_a_deleted_newsletter_is_deleted`; `deleting_records_who_and_when`; `restoring_within_the_window_brings_it_back_published`; `restoring_after_the_window_is_permanently_deleted`; `a_publish_raced_by_a_delete_answers_deleted` (hook); `only_published_newsletters_are_listed_publicly_newest_first`; `get_published_hides_drafts_and_deleted`. (No role lacks `can_manage_newsletters` today, so the `Forbidden` branch is pinned by Task 1's `admins_and_owners_manage_newsletters` and by each operation calling the check first; add no test that needs a fake role.)
- [ ] **Step 3: Run** `SQLX_OFFLINE=true cargo test --lib newsletter_service`; fails.
- [ ] **Step 4: Implement.** `purgeable_before = now - window`.
- [ ] **Step 5: Run** `SQLX_OFFLINE=true make test.unit`; passes.
- [ ] **Step 6: Commit** `feat(domain, newsletter): create, edit, publish, delete and restore newsletters`.

---

### Task 3: Newsletter images in the service

**Files:** `src/lib/domain/newsletter/ports/newsletter_images.rs`, extend `newsletter_datastore.rs`, `newsletter_service.rs`, `dto/newsletter.rs`.

**Interfaces:**
- Produces `NewsletterImagesPort`:
  - `issue_upload(&NewsletterId, ImageKind, ImageContentType, ImageSize) -> Future<Result<ImageUpload, anyhow::Error>>`; `ImageUpload { object_key: ObjectKey, url: String, method: String, headers: Vec<(String, String)>, expires_at: DateTime<Utc> }`.
  - `inspect(&ObjectKey, ImageKind) -> Future<Result<ImageInspection, anyhow::Error>>`; `ImageInspection { Missing, TooLarge, NotAnImage, Valid { content_type: ImageContentType, size_bytes: u64 } }` (size checked against `kind.max_bytes()`, type by magic bytes).
  - `delete(&ObjectKey) -> Future<Result<(), anyhow::Error>>`.
  - `public_url(&ObjectKey) -> String` (synchronous).
- Extends `NewsletterDatastorePort`:
  - `start_image_upload(&NewsletterId, ImageKind, &ObjectKey, expires_at, &AuditEvent) -> Result<(), anyhow::Error>` (stores `pending`).
  - `confirm_image(&Newsletter, ImageKind, &ObjectKey, size_bytes, ImageContentType, &AuditEvent) -> Result<Option<ObjectKey>, ConfirmImageStoreError>`: MUST, under the Newsletter row lock, refuse `NotPending` unless the key is a `pending` upload of that kind for that Newsletter, not expired; refuse `StatusChanged` if the Newsletter is Deleted; mark it `current`, the previous `current` `replaced`, and return the replaced key.
  - `remove_image(&Newsletter, ImageKind, &AuditEvent) -> Result<Option<ObjectKey>, ConfirmImageStoreError>`.
- Extends `NewsletterServicePort` (service becomes `NewsletterService<D, I>`, `new(datastore, images, restore_window)`):
  - `start_image_upload(&AuthenticatedAccount, &NewsletterId, ImageKind, ImageContentType, size_bytes: u64) -> Result<ImageUpload, ImageUploadError{Forbidden, NotFound, Deleted, TooLarge, Unknown}>`
  - `confirm_image(&AuthenticatedAccount, &NewsletterId, ImageKind, ObjectKey) -> Result<Newsletter, ConfirmImageError{Forbidden, NotFound, Deleted, NotPending, Invalid(String), Unknown}>`
  - `remove_image(&AuthenticatedAccount, &NewsletterId, ImageKind) -> Result<Newsletter, RemoveImageError{Forbidden, NotFound, Deleted, Unknown}>`
  - `image_url(&ObjectKey) -> String` (delegates to the port).
- After a successful confirm or remove commits, the service deletes the replaced or removed object; a delete failure is logged with the key and does not fail the request. A failed inspection deletes the uploaded object and returns `Invalid` with the reason (`"upload not found"`, `"image is larger than 1 MiB"` / `"5 MiB"`, `"file is not a PNG, JPEG or WebP image"`).

- [ ] **Step 1: Fakes**: `InMemoryNewsletterImages` (records issued uploads, a `put(key, bytes)` helper that "uploads", deletes) and the datastore fake's image methods.
- [ ] **Step 2: Write failing tests:** `starting_an_upload_records_it_pending_with_an_audit_event`; `an_icon_declared_over_one_mebibyte_is_too_large` (no upload issued); `confirming_a_valid_upload_makes_it_current_and_deletes_the_previous_object`; `confirming_an_html_file_is_invalid_and_deletes_it` *(Review Focus)*; `confirming_an_unknown_key_is_not_pending`; `confirming_an_expired_upload_is_not_pending`; `a_failed_delete_of_the_replaced_object_still_succeeds`; `removing_an_image_clears_it_and_deletes_the_object`; `images_of_a_deleted_newsletter_are_refused`.
- [ ] **Step 3: Run**; fails. **Step 4: Implement.** **Step 5: Run** `make test.unit`; passes.
- [ ] **Step 6: Commit** `feat(domain, newsletter): attach and remove newsletter images`.

---

### Task 4: Postgres newsletter datastore

**Files:** `migrations/<ts>_create_newsletters.sql`, `src/lib/outbound/datastore/newsletter_datastore.rs`, `outbound/datastore/mod.rs`, `tests/inbound/http/newsletter_datastore.rs`, `.sqlx/`.

**Interfaces:** consumes `NewsletterDatastorePort` (Tasks 2–3), `audit::record`. Produces `NewsletterDatastore::new(PostgresClient)`.

- [ ] **Step 1: Migration** per the spec's `newsletters` and `newsletter_images` tables, plus `published_at`/`published_by`, `deleted_at`/`deleted_by` CHECK, `newsletter_images.expires_at timestamptz NOT NULL`. Indexes: unique `lower(name) WHERE status <> 'purged'`, unique `slug WHERE status <> 'purged'`, unique `(newsletter_id, kind) WHERE status = 'current'`, index on `(status, published_at DESC)`. Triggers `record_change()` on both tables. Grants: `SELECT, INSERT, UPDATE` on both.
- [ ] **Step 2: Write failing integration tests** (runtime role via `db_settings()`, rows via `pool()`): `a_newsletter_and_its_audit_event_commit_together`; `names_collide_ignoring_case_and_space` *(Review Focus)*; `slugs_get_the_first_free_suffix`; `a_restorable_deleted_newsletter_keeps_its_name` ; `an_expired_deleted_newsletter_is_purged_when_its_name_is_claimed` (status `purged`, `newsletter.purged` event, no unmatched change records); `update_refuses_a_stale_status`; `confirming_an_image_replaces_the_current_one`; `confirming_a_foreign_or_expired_key_is_not_pending`; `published_newsletters_list_newest_first_and_paginate`; `purged_newsletters_are_never_found`.
- [ ] **Step 3: Run** `SQLX_OFFLINE=true cargo test --locked --test integration newsletter_datastore`; fails.
- [ ] **Step 4: Implement.** Lock order within a transaction: `newsletters` rows (`FOR NO KEY UPDATE`, ordered by id) then `newsletter_images`. Purge-on-claim locks the colliding rows first.
- [ ] **Step 5: Run** the tests; `make db.prepare`; commit `.sqlx/`.
- [ ] **Step 6: Commit** `feat(datastore, newsletter): store newsletters and their images`.

---

### Task 5: Object storage client in `infra`

**Files:** `src/lib/infra/clients/object_storage/{mod.rs, client.rs, s3.rs, error.rs}`, `src/lib/app/config/storage_settings.rs` (+ `settings.rs`), `Cargo.toml`, `compose.yaml`, `configuration/{base,local,docker,production}.yaml`, `.env.example`, `tests/conf/test_storage.rs`, `tests/inbound/http/object_storage.rs`.

**Interfaces:**
- Produces trait `ObjectStorage: Send + Sync + Clone + 'static`:
  - `presign_put(&self, key: &str, content_type: &str, content_length: u64, expires_in: Duration) -> Future<Result<PresignedRequest, ObjectStorageError>>`; `PresignedRequest { url: String, method: String, headers: Vec<(String, String)> }`.
  - `head(&self, key) -> Future<Result<Option<ObjectMeta>, ObjectStorageError>>`; `ObjectMeta { size_bytes: u64, content_type: Option<String> }`.
  - `read_prefix(&self, key, bytes: u64) -> Future<Result<Vec<u8>, ObjectStorageError>>`.
  - `delete(&self, key) -> Future<Result<(), ObjectStorageError>>` (deleting a missing key is `Ok`).
- Produces `S3ObjectStorage::new(S3Config { endpoint: Option<String>, region: String, bucket: String, force_path_style: bool, access_key_id: SecretString, secret_access_key: SecretString }) -> Self`; `Debug` redacts both secrets.
- Produces `StorageSettings { endpoint: Option<String>, region, bucket, force_path_style: bool, access_key_id: SecretString, secret_access_key: SecretString, cdn_base_url: String, upload_expiry_minutes: u32 }` with `validated_cdn_base_url() -> anyhow::Result<String>` (absolute http/https, no fragment, trailing `/` trimmed).
- `ObjectStorageError` carries a message and never a vendor type or credential.

- [ ] **Step 1: Harness** `tests/conf/test_storage.rs`: `spawn_storage() -> TestStorage` starting `testcontainers_modules::minio::MinIO`, creating a bucket, exposing `config() -> S3Config` and `client() -> S3ObjectStorage`. Add the `minio` feature to `testcontainers-modules`.
- [ ] **Step 2: Write failing tests** `object_storage.rs`: `a_presigned_put_with_its_headers_uploads` (reqwest PUT with the returned headers succeeds; `head` reports the size); `a_put_with_a_different_length_is_refused` (declares 1 000, sends 2 000 bytes, store answers 403) *(Review Focus)*; `head_of_a_missing_key_is_none`; `read_prefix_returns_the_first_bytes`; `delete_removes_and_tolerates_missing`; unit: `debug_hides_credentials`, `cdn_base_url_must_be_absolute_without_fragment`.
- [ ] **Step 3: Run**; fails. **Step 4: Implement** with `aws-sdk-s3` (static credentials provider, `force_path_style`, custom endpoint; `PutObject` presigned with `content_type` and `content_length` set so they are signed).
- [ ] **Step 5: Config and compose.** `base.yaml`: `storage.region: us-east-1`, `bucket: jarida-media`, `force_path_style: false`, `upload_expiry_minutes: 15`, no credentials, no `cdn_base_url`; `local.yaml`/`docker.yaml`: MinIO endpoint (`http://127.0.0.1:9000` / `http://minio:9000`), `force_path_style: true`, development credentials (`minioadmin`/`minioadmin`, marked development-only), `cdn_base_url: http://127.0.0.1:9000/jarida-media`; `production.yaml`: comments for `APP_STORAGE__ACCESS_KEY_ID`, `APP_STORAGE__SECRET_ACCESS_KEY`, `APP_STORAGE__CDN_BASE_URL`. `compose.yaml`: `minio` service (profile `database`) and a one-shot `minio-init` (`minio/mc`) that creates the bucket and sets anonymous download.
- [ ] **Step 6: Run** the tests, `make test.unit`; pass.
- [ ] **Step 7: Commit** `feat(infra): add an S3-compatible object storage client`.

---

### Task 6: Newsletter images adapter

**Files:** `src/lib/outbound/storage/{mod.rs, newsletter_images.rs}`, `src/lib/outbound/mod.rs`, `tests/inbound/http/newsletter_images.rs`.

**Interfaces:** consumes `NewsletterImagesPort` (Task 3) and `ObjectStorage` (Task 5). Produces `ObjectStorageNewsletterImages<O: ObjectStorage>::new(storage: O, cdn_base_url: String, upload_expiry: TimeDelta)`.

- [ ] **Step 1: Write failing tests:** unit `keys_follow_the_layout` (`newsletters/<id>/icon/<uuid>`, unique per call), `public_urls_join_the_cdn_base_url`; integration against MinIO: `an_issued_upload_accepts_the_declared_png`; `inspecting_a_valid_png_is_valid`; `inspecting_an_html_file_named_png_is_not_an_image` *(Review Focus)*; `inspecting_an_oversized_icon_is_too_large` (upload directly with the admin client, bypassing the presign); `inspecting_a_missing_key_is_missing`.
- [ ] **Step 2: Run**; fails. **Step 3: Implement** (`read_prefix` 12 bytes, `ImageContentType::from_magic_bytes`). **Step 4: Run**; passes.
- [ ] **Step 5: Commit** `feat(storage): store newsletter images in object storage`.

---

### Task 7: Subscriptions belong to a Newsletter

**Files:** `migrations/<ts>_subscriptions_belong_to_newsletters.sql`; `src/lib/domain/newsletter/{entities/subscription.rs, ports/subscription_datastore.rs, ports/subscription_service.rs, ports/dto/{subscribe_request,confirm_request}.rs, ports/email_sender.rs, service.rs}`; `src/lib/outbound/datastore/subscription_datastore.rs`; `src/lib/outbound/email/*`; `tests/inbound/http/subscription_datastore.rs`; existing subscription integration tests.

**Interfaces:**
- `Subscription` gains `newsletter_id: NewsletterId` (`pending(subscriber, newsletter_id)`, `restore(..)` gains it, getter).
- `SubscribeRequest::new(newsletter_id: NewsletterId, name, email)`.
- `SubscribeError` gains `NewsletterUnavailable` (Draft, Deleted or unknown). `ConfirmError` gains `NewsletterDeleted`.
- `SubscriptionDatastorePort` changes:
  - `find_newsletter(&NewsletterId) -> Result<Option<NewsletterSummary>, anyhow::Error>`; `NewsletterSummary { id, name: NewsletterName, status: NewsletterStatus }`.
  - `find_latest_subscription(&Subscriber, &NewsletterId)`.
  - `insert_subscription` and `renew_confirmation_request` MUST lock the Newsletter row `FOR SHARE` and refuse `NewsletterUnavailable` unless it is Published; `expected_latest` is the latest Subscription *to that Newsletter*.
  - `save_subscriber` no longer updates the name of an existing Subscriber (`ON CONFLICT (id) DO NOTHING`).
  - `update_subscription_status` MUST lock the Newsletter row `FOR SHARE` and refuse `ConfirmError::NewsletterDeleted` if it is Deleted.
- `EmailSenderPort::send_confirmation_request(&Subscriber, &NewsletterName, &ConfirmationToken)`; both senders put the Newsletter name in the subject (`Confirm your subscription to <name>`) and body.
- Removed: `Subscription::change_subscriber_name`, the rename in `try_subscribe`.
- The Postgres `delete`/`update` of a Newsletter (Task 4) already takes `FOR NO KEY UPDATE`, which conflicts with `FOR SHARE`, so a Subscribe and a delete serialise.

- [ ] **Step 1: Migration**: refuse if `subscriptions` has rows (`DO $$ BEGIN IF EXISTS (SELECT 1 FROM subscriptions) THEN RAISE EXCEPTION 'subscriptions must be empty: there is no Newsletter to give them'; END IF; END $$;`), add `newsletter_id uuid NOT NULL REFERENCES newsletters(id)`, replace the two indexes per the spec.
- [ ] **Step 2: Write failing service tests:** `two_newsletters_can_be_subscribed_with_one_email`; `subscribing_to_a_while_b_is_pending_starts_a_new_one_for_a` (the brief's breakage); `a_confirmed_a_does_not_make_b_a_duplicate`; `subscribing_again_never_renames` (name stays the first one); `the_confirmation_request_limit_counts_across_newsletters`; `subscribing_to_a_draft_or_deleted_newsletter_is_unavailable`; `confirming_for_a_deleted_newsletter_is_refused_and_stays_pending`; `the_confirmation_names_the_newsletter`.
- [ ] **Step 3: Write failing integration tests:** `the_confirmed_index_is_per_newsletter`; `a_subscribe_after_a_committed_delete_is_unavailable` *(Review Focus)* (delete in one transaction, then `insert_subscription` → `NewsletterUnavailable`, no row); `a_delete_waits_for_an_in_flight_subscribe` (hold `FOR SHARE` in a transaction, run the delete concurrently, assert it completes only after); `an_existing_subscriber_keeps_their_name`. Update the existing subscription tests to create a Published Newsletter first.
- [ ] **Step 4: Run**; fails. **Step 5: Implement**, update email senders and their tests. **Step 6: Run** both suites; `make db.prepare`.
- [ ] **Step 7: Commit** `feat(domain, subscription): subscribe to one newsletter at a time`.

---

### Task 8: Audit subscriber actions

**Files:** `migrations/<ts>_audit_subscriber_actions.sql`; `src/lib/outbound/datastore/{audit.rs, subscription_datastore.rs}`; `src/lib/domain/newsletter/{service.rs, ports/subscription_datastore.rs}`; `src/lib/domain/audit/audit_event.rs`; `tests/inbound/http/subscription_datastore.rs`.

**Interfaces:**
- `AuditAction::{SubscriptionRequested, SubscriptionConfirmed}` → `subscription.requested`, `subscription.confirmed`; `Resource::subscription(&SubscriptionId)`.
- `insert_subscription`, `renew_confirmation_request` and `update_subscription_status` take `&AuditEvent` and record it first.
- `audit::record` writes `actor_subscriber_id` for `Actor::Subscriber`.

- [ ] **Step 1: Migration**: `audit_events.actor_kind` CHECK gains `'subscriber'`; add `actor_subscriber_id uuid NULL REFERENCES subscribers(id)` and grant `INSERT (actor_subscriber_id)` to `jarida_app`; triggers `record_change()` on `subscriptions`, `record_change('name','email')` on `subscribers`.
- [ ] **Step 2: Write failing tests:** `a_subscribe_writes_subscription_requested_by_the_subscriber`; `a_resend_is_requested_with_resend_true`; `a_confirm_writes_subscription_confirmed`; `subscriber_change_records_exclude_name_and_email`; `subscribe_and_confirm_leave_no_unmatched_changes` (run `scripts/database/audit/unmatched_changes.sql`).
- [ ] **Step 3: Run**; fails. **Step 4: Implement.** **Step 5: Run**; `make db.prepare`.
- [ ] **Step 6: Commit** `feat(audit, subscription): audit subscribe and confirm as the subscriber`.

---

### Task 9: Public newsletter endpoints and subscribing by id

**Files:** `src/lib/inbound/http/newsletters/**` (new: `newsletters_api.rs`, `handlers/{list_newsletters, get_newsletter, subscribe}/...`, `handlers/dto/newsletter_dto.rs`), move `subscriptions/handlers/subscribe` here; `src/lib/inbound/http/subscriptions/subscriptions_api.rs` keeps `/confirm` only; `src/lib/inbound/http/{api.rs, test_support.rs}`.

**Interfaces:**
- `ApiV1::scope<S, A, N>(subscription_service, access_service, newsletter_service: web::Data<N>)` with `N: NewsletterServicePort`.
- Routes: `GET /api/v1/newsletters?page=&per_page=` → `200` list of `{id, name, slug, description, icon_url, banner_url}` (nulls when absent); `GET /api/v1/newsletters/{id}` → `200` or `404`; `POST /api/v1/newsletters/{id}/subscriptions` `{name, email}` → as today, plus `NewsletterUnavailable` → `404`; malformed `{id}` → `404`; `page`/`per_page` outside range → `400`.
- Confirm: `ConfirmError::NewsletterDeleted` → `410` `"this newsletter is no longer available"`.
- `test_support::UnusedNewsletterService` and a configurable stub.

- [ ] **Step 1: Write failing handler tests:** `the_public_list_returns_published_newsletters_with_image_urls`; `per_page_over_one_hundred_is_400`; `a_draft_or_deleted_newsletter_is_404`; `subscribing_by_id_returns_the_pending_subscription`; `subscribing_to_an_unavailable_newsletter_is_404`; `a_malformed_newsletter_id_is_404`; `confirming_for_a_deleted_newsletter_is_410`. Update existing subscribe tests to the new path.
- [ ] **Step 2: Run**; fails. **Step 3: Implement.** **Step 4: Run** `make test.unit`; passes.
- [ ] **Step 5: Commit** `feat(newsletters): list newsletters and subscribe by id`.

---

### Task 10: Admin newsletter endpoints

**Files:** `src/lib/inbound/http/admin/newsletters/**` (handlers per use case), `src/lib/inbound/http/admin/admin_api.rs` (routes become `<A, N>`).

**Interfaces:** routes under `/api/v1/admin/newsletters`, each authenticating first through `admin/handlers/caller.rs::authenticate`, then parsing, then calling the service:
- `GET /` (list, all non-purged with `status`, `published_at`, `deleted_at`, `deleted_by`, `restorable_until`), `GET /{id}`, `POST /` `{name, description}` → `201`, `PATCH /{id}` → `200`, `POST /{id}/publish` → `200`, `DELETE /{id}` → `200` with `restorable_until`, `POST /{id}/restore` → `200`.
- `POST /{id}/images/{icon|banner}/uploads` `{content_type, size_bytes}` → `201` `{object_key, url, method, headers, expires_at}`; `POST /{id}/images/{icon|banner}` `{object_key}` → `200`; `DELETE /{id}/images/{icon|banner}` → `200`.
- Mapping: `Forbidden` → `403`; `NotFound` → `404`; `NameTaken`, `Deleted`, `AlreadyDeleted`, `NotDeleted` → `409`; `PermanentlyDeleted` → `410`; `TooLarge`, unsupported content type, `NotPending`, `Invalid` → `400` with the reason; unknown `{icon|banner}` → `404`.

- [ ] **Step 1: Write failing handler tests** (one per route and mapping above, through a configurable stub): `creating_returns_201_as_a_draft`; `a_taken_name_is_409`; `publishing_returns_the_published_newsletter`; `restoring_after_the_window_is_410`; `delete_returns_restorable_until`; `starting_an_upload_returns_the_presigned_request`; `an_svg_upload_is_400`; `confirming_an_invalid_image_is_400_with_the_reason`; `an_unknown_image_kind_is_404`; `every_admin_route_without_a_token_is_401`.
- [ ] **Step 2: Run**; fails. **Step 3: Implement.** **Step 4: Run** `make test.unit`; passes.
- [ ] **Step 5: Commit** `feat(admin, newsletters): manage newsletters and their images`.

---

### Task 11: Wiring, configuration and end-to-end tests

**Files:** `src/lib/app/application.rs`, `src/lib/app/config/newsletter_settings.rs` (+ `settings.rs`), `configuration/base.yaml`, `tests/conf/test_app.rs`, `tests/inbound/http/newsletters.rs`, `docs/api/README.md`.

**Interfaces:**
- `NewsletterSettings { restore_window_days: u32 }` (`base.yaml` 30) with `restore_window() -> anyhow::Result<RestoreWindow>`.
- `pub fn newsletter_service(configuration: &Settings, postgres: PostgresClient) -> anyhow::Result<NewsletterService<NewsletterDatastore, ObjectStorageNewsletterImages<S3ObjectStorage>>>`, validated at startup (window ≥ 1, CDN URL, storage credentials present); passed as `ApiV1::scope`'s third argument.
- `spawn_app()` also starts MinIO (Task 5 harness) and points `storage` at it; `TestApp::storage()` exposes it.

- [ ] **Step 1: Write failing end-to-end tests** in `tests/inbound/http/newsletters.rs` (Owner via `cli::create_owner`, login as in `admin_auth.rs`):
  - `a_draft_is_invisible_until_published_then_subscribable`;
  - `a_deleted_newsletter_refuses_subscribe_and_confirm_until_restored` (Pending Subscription's confirm → `410`, restore, confirm → `200`);
  - `restoring_after_thirty_days_is_410_and_frees_the_name` (backdate `deleted_at` by 31 days with the owner pool, restore → `410`, create with the same name → `201`, old row `purged`);
  - `an_icon_uploads_through_the_presigned_request_and_shows_its_cdn_url` (PUT a real PNG to the returned URL with the returned headers, confirm, public list shows `<cdn>/<key>`);
  - `replacing_the_icon_deletes_the_old_object`;
  - `the_whole_flow_leaves_no_unmatched_changes`.
- [ ] **Step 2: Run** `cargo test --test integration newsletters`; fails.
- [ ] **Step 3: Implement** wiring and settings.
- [ ] **Step 4: Run** `make ci.check`; passes.
- [ ] **Step 5: Docs**: `docs/api/README.md` lists the public and admin newsletter endpoints, the upload flow, the moved subscribe route, and the new `storage` and `newsletters` settings.
- [ ] **Step 6: Commit** `feat(app): wire newsletters and object storage into the server`.
