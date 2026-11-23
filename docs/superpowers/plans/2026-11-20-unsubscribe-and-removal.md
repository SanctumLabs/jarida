# Unsubscribe and Removal Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Subscription can end in three ways. The Subscriber can Unsubscribe with an Unsubscribe Token, an Admin can find it by email and remove it, and it Closes when its Newsletter is purged. An ended Subscription never comes back.

**Architecture:**
- The `Subscription` entity gains three final statuses and an `ended_at`.
- The Unsubscribe Token is an HMAC of the Subscription id, behind a domain port, so nothing usable is stored.
- `SubscriptionService` gains `unsubscribe`, `lookup`, `remove` and `unsubscribe_link`.
- One new datastore write, `end_subscription`, follows the existing lock order. The existing `purge` closes the Subscriptions it leaves behind.

**Tech Stack:** Rust 2024, actix-web 4, sqlx 0.9 / Postgres 17, `sha2` 0.11 (already present), plus `hmac` at the release that matches `sha2` 0.11.

**Spec:** `docs/superpowers/specs/2026-11-19-unsubscribe-and-removal-design.md` (approved)

## Global Constraints

**Statuses**
- Stored `subscriptions.status` values are `pending`, `confirmed`, `unsubscribed`, `removed` and `closed`.
- Expired is computed and never stored.
- The three ending statuses are final.
- Every ending sets `ended_at`.

**Unsubscribe Token**
- Its format is `<subscription uuid>.<MAC>`.
- The MAC is HMAC-SHA256 over the Subscription id, keyed with `subscriptions.unsubscribe_secret_key`, and URL-safe encoded.
- It is verified in constant time.
- It never confirms, and a Confirmation Token never unsubscribes.

**New settings**
- `subscriptions.unsubscribe_secret_key`: at least 32 bytes, with the same rules as `auth.secret_key`. Development values go in local.yaml and docker.yaml. Production uses `APP_SUBSCRIPTIONS__UNSUBSCRIBE_SECRET_KEY`.
- `subscriptions.unsubscribe_url`: validated like `auth.invite_url`.
- Startup fails if either is missing or invalid.

**HTTP**
- No `GET` ever ends a Subscription, and there is no `GET` preview.
- Public `POST /api/v1/subscriptions/unsubscribe` `{token}`:
  - `200 {newsletter_id, newsletter_name, status}`;
  - `404` for a malformed token, a bad MAC or an unknown id, all with the same body.
- Admin `POST /api/v1/admin/newsletters/{id}/subscriptions/lookup` `{email}`:
  - `200 {subscription_id, status, subscribed_at, ended_at}` for the latest Subscription by `subscribed_at`, then id. `status` is one of `pending|expired|confirmed|unsubscribed|removed|closed`.
  - `404` alike for an unknown email, no Subscription, or an unknown or purged Newsletter.
- Admin `POST /api/v1/admin/newsletters/{id}/subscriptions/{subscription_id}/removal` `{reason?}`:
  - `200 {subscription_id, status, ended_at}`;
  - `404` if the Subscription isn't on that Newsletter, or the Newsletter is purged.
  - `reason` is at most 500 characters and goes into the Audit Event details only.

**Endings**
- Ending an already-ended Subscription answers `200` with its existing status. It writes nothing and records no Audit Event.
- Unsubscribe and Removal are allowed whatever the Newsletter's status: Draft, Published or Deleted.
- Confirm on an ended Subscription answers `410`, via `ConfirmError::Ended`.

**Audit**
- `subscription.unsubscribed`: `Actor::Subscriber`.
- `subscription.removed`: `Actor::Account`, with detail `reason` when given.
- At purge, the existing `newsletter.purged` event gains the detail `closed_subscriptions`, a count. There is no per-Subscription event.

**Lock order for every ending:** `audit::record`, then Newsletter `FOR SHARE`, then Subscriber, then Subscription `FOR UPDATE`. At that point, re-read the status. If it has already ended, drop the transaction. The `UPDATE` is guarded with `status IN ('pending','confirmed')`.

**Project rules (AGENTS.md)**
- Layering: the domain uses no sqlx, actix or crypto crates.
- Value objects are parsed at the edge.
- One error enum per operation.
- `ApiV1::scope` app-data types must match.
- `query!` changes are followed by `make db.prepare`, and `.sqlx/` is committed.
- Migrations are append-only and carry explicit grants.
- CONTEXT.md is updated in the same change.
- Commits are Conventional Commits.
- `make ci.check` is green before each task's last commit.

## Review Focus

1. **Expired.** A Pending Subscription past its Confirmation Window can be unsubscribed, and its status stays readable. The test is `an_expired_subscription_can_be_unsubscribed` (Task 3).
2. **Confirm after Unsubscribe.** It answers `410`, and the status stays `unsubscribed`. The datastore must not treat the guarded `UPDATE`'s zero rows as success for an ended Subscription. The test is `confirming_an_unsubscribed_subscription_is_ended`, in both Task 3 and Task 4.
3. **Restore after Unsubscribe.** Unsubscribing from a Deleted but restorable Newsletter, then restoring the Newsletter, leaves the Subscription `unsubscribed`. The test is `an_unsubscribe_survives_a_restore` (Task 8).
4. **A token for one Subscription never verifies as another.** This covers a valid MAC with a different id, and a truncated or padded MAC. The test is `a_token_never_verifies_for_another_subscription` (Task 2).
5. **Removal across Newsletters.** Removing Newsletter B's Subscription through Newsletter A's route answers `404` and changes nothing. The test is `removing_another_newsletters_subscription_is_not_found` (Task 3), with a handler mapping in Task 7.

---

### Task 1: Ended statuses, the entity and the glossary

**Files:**
- Modify: `src/lib/domain/newsletter/values/subscription_status.rs`
- Modify: `src/lib/domain/newsletter/entities/subscription.rs`
- Modify: `src/lib/domain/newsletter/ports/dto/confirm_request.rs` (add `ConfirmError::Ended`)
- Modify: `src/lib/domain/audit/audit_event.rs`
- Modify: `CONTEXT.md`

**Interfaces:**
- Produces:
  - `SubscriptionStatus::{Unsubscribed, Removed, Closed}`, with `as_str` and `TryFrom<&str>` covering all five, plus `is_ended() -> bool`.
  - `Subscription::restore(id, subscriber, newsletter_id, status, subscribed_at, confirmation_requested_at, ended_at: Option<DateTime<Utc>>)`.
  - `Subscription::ended_at() -> Option<&DateTime<Utc>>`.
  - `Subscription::end(&mut self, status: SubscriptionStatus, now: DateTime<Utc>) -> Result<(), AlreadyEnded>`. It accepts only an ending status, and an ended Subscription returns `AlreadyEnded`.
  - `Subscription::confirm` returns `Err(ConfirmRefused::Ended)` on an ended Subscription. Make its error an enum `ConfirmRefused { Expired { expired_at }, Ended }`, and update the one caller in `service.rs`.
  - `is_current` is false for ended Subscriptions.
  - `ConfirmError::Ended`.
  - `AuditAction::{SubscriptionUnsubscribed, SubscriptionRemoved}`, which serialize to `subscription.unsubscribed` and `subscription.removed`.

- [ ] **Step 1: Write the failing tests.**
  - `ending_statuses_round_trip_as_text`: all five statuses survive `as_str` and back.
  - `only_ending_statuses_are_ended`.
  - `ending_sets_the_status_and_ended_at`.
  - `ending_twice_is_already_ended`: the second call leaves the first status and time.
  - `ending_with_pending_is_refused`.
  - `an_ended_subscription_is_not_current`.
  - `confirming_an_ended_subscription_is_refused`, for each of the three ending statuses.
  - Two new action rows in the audit `as_str` table test.
- [ ] **Step 2: Run** `SQLX_OFFLINE=true cargo test --lib subscription`. Expect it to fail to compile.
- [ ] **Step 3: Implement.** Fix every caller of `restore`, which currently passes no `ended_at`; give them `None`.
- [ ] **Step 4: Update CONTEXT.md, following spec § CONTEXT.md:**
  - Add the terms Unsubscribe Token, Unsubscribed, Removed (Subscription; distinct from the Account Status Removed), Closed, Ended and Admin Lookup.
  - Replace "A Confirmed Subscription ends by Unsubscribe or Removal" with "A Pending or Confirmed Subscription ends by Unsubscribe, Removal or Closing".
  - Add that Confirm refuses an Ended Subscription.
- [ ] **Step 5: Run** `SQLX_OFFLINE=true make test.unit`, then fmt and clippy. All should pass.
- [ ] **Step 6: Commit** with `feat(domain, subscription): end subscriptions as unsubscribed, removed or closed`.

### Task 2: The Unsubscribe Token and its signer

**Files:**
- Create: `src/lib/domain/newsletter/values/unsubscribe_token.rs`
- Create: `src/lib/domain/newsletter/ports/unsubscribe_tokens.rs`
- Create: `src/lib/outbound/tokens/{mod.rs, hmac_unsubscribe_tokens.rs}`
- Modify: `src/lib/outbound/mod.rs` and `Cargo.toml` (add `hmac`)
- Modify: `src/lib/app/config/subscription_settings.rs` (+ tests)
- Modify: `configuration/{base,local,docker,production}.yaml`, `.env.example`
- Modify: `src/lib/app/config/settings.rs` tests: the production password test must supply the new secret as an override.

**Interfaces:**
- Produces:
  - `UnsubscribeToken::parse(raw: &str) -> Result<UnsubscribeToken, UnsubscribeTokenError>`. It checks shape only: a uuid, a `.`, then a non-empty URL-safe MAC. `UnsubscribeToken::subscription_id() -> SubscriptionId`, `as_str()`.
  - Port `UnsubscribeTokensPort: Send + Sync + Clone + 'static`, with:
    - `issue(&SubscriptionId) -> UnsubscribeToken`;
    - `verify(&UnsubscribeToken) -> bool`.
  - Adapter `HmacUnsubscribeTokens::new(secret: SecretString)`. Its `Debug` redacts the secret.
  - `SubscriptionSettings` gains `unsubscribe_secret_key: SecretString` and `unsubscribe_url: String`, with:
    - `validated_unsubscribe_secret() -> anyhow::Result<SecretString>`, at least 32 bytes;
    - `validated_unsubscribe_url() -> anyhow::Result<String>`, with the same rules as `AuthSettings::validated_invite_url`. Reuse that helper's logic rather than copying it, by extracting a shared function if needed.
  - local.yaml and docker.yaml: a development secret, marked development-only, and `unsubscribe_url: "http://127.0.0.1:8900/docs/unsubscribe"`.

- [ ] **Step 1: Write the failing tests.**
  - Value tests:
    - `a_token_parses_into_its_subscription_id`;
    - `malformed_tokens_are_refused`, for no dot, a bad uuid, an empty MAC and non-URL-safe characters.
  - Adapter tests:
    - `an_issued_token_verifies`;
    - `a_token_never_verifies_for_another_subscription`, covering a MAC moved onto another id, a truncated MAC and an extra character;
    - `a_token_from_another_key_does_not_verify`;
    - `debug_hides_the_secret`.
  - Settings tests:
    - `a_short_unsubscribe_secret_is_refused`;
    - `the_unsubscribe_url_must_be_absolute_without_fragment`;
    - local and docker load both new values.
- [ ] **Step 2: Run** the focused tests. Expect them to fail.
- [ ] **Step 3: Implement.** Compare MACs with `hmac`'s `verify_slice`, which is constant-time.
- [ ] **Step 4: Run** `SQLX_OFFLINE=true make test.unit`, then fmt and clippy. All should pass.
- [ ] **Step 5: Commit** with `feat(subscriptions): sign unsubscribe tokens`.

### Task 3: Service operations

**Files:**
- Modify: `src/lib/domain/newsletter/ports/subscription_datastore.rs`
- Modify: `src/lib/domain/newsletter/ports/subscription_service.rs`
- Create: `src/lib/domain/newsletter/ports/dto/{unsubscribe.rs, admin_subscription.rs}`
- Create: `src/lib/domain/newsletter/values/removal_reason.rs`
- Modify: `src/lib/domain/newsletter/service.rs`, its in-memory datastore, and its tests.

**Interfaces:**
- Consumes: Task 1's entity API and Task 2's `UnsubscribeTokensPort`, `UnsubscribeToken` and `unsubscribe_url`.
- The service becomes `SubscriptionService<D, E, T: UnsubscribeTokensPort>`, built with `new(datastore, email_sender, tokens, unsubscribe_url: String, confirmation_window, confirmation_request_limit)`. Fix every construction site, including the tests.
- New datastore port methods:
  - `find_subscription(&SubscriptionId) -> Result<Option<Subscription>, anyhow::Error>`.
  - `end_subscription(&Subscription, &AuditEvent) -> Result<EndOutcome, anyhow::Error>`.
    - `EndOutcome::{Ended, AlreadyEnded(SubscriptionStatus, DateTime<Utc>)}`.
    - It takes the lock order from the Global Constraints. It stores `status` and `ended_at` from the entity only if the stored status is `pending` or `confirmed`. Otherwise it returns `AlreadyEnded` with the stored values and drops the transaction, so the event rolls back.
  - `find_latest_subscription_by_email(&NewsletterId, &EmailAddress) -> Result<Option<Subscription>, anyhow::Error>`, which returns the latest by `subscribed_at` desc, then id desc.
  - `find_newsletter` already exists. A purged Newsletter must read as `None` there for admin use. Check the adapter, and add a test in Task 4 if it doesn't already return `None`.
- New service port methods:
  - `unsubscribe(&UnsubscribeToken) -> Result<Unsubscribed, UnsubscribeError>`.
    - `Unsubscribed { newsletter_id, newsletter_name, status: SubscriptionStatus }`.
    - `UnsubscribeError::{UnknownToken, Unknown(anyhow::Error)}`. It answers `UnknownToken` for a failed verify or a missing Subscription.
  - `lookup(&AuthenticatedAccount, &NewsletterId, &EmailAddress) -> Result<AdminSubscription, LookupError>`.
    - `AdminSubscription { subscription_id, status: AdminSubscriptionStatus, subscribed_at, ended_at }`, where `AdminSubscriptionStatus` adds a computed `Expired`.
    - `LookupError::{Forbidden, NotFound, Unknown}`.
  - `remove(&AuthenticatedAccount, &NewsletterId, &SubscriptionId, Option<RemovalReason>) -> Result<AdminSubscription, RemoveError>`.
    - `RemoveError::{Forbidden, NotFound, Unknown}`. `NotFound` covers a Subscription on another Newsletter and a missing or purged Newsletter.
  - `unsubscribe_link(&Subscription) -> String`, which builds `<unsubscribe_url>?token=<token>`.
- `RemovalReason::new(raw) -> Result<_, _>`: `SafeString::parse_up_to(trimmed, 500)`.
- Permission: `Role::can_manage_newsletters`, checked first, as admin operations already do.
- Confirm's error mapping: `ConfirmRefused::Ended` maps to `ConfirmError::Ended`.

- [ ] **Step 1: Write the failing service tests.**
  - `unsubscribing_a_confirmed_subscription_ends_it_with_an_event`: the event is `subscription.unsubscribed` and its actor is the Subscriber.
  - `an_expired_subscription_can_be_unsubscribed`.
  - `unsubscribing_twice_records_one_event`: the second answer carries the existing status.
  - `unsubscribing_a_removed_subscription_reports_removed`.
  - `a_bad_token_is_unknown`.
  - `confirming_an_unsubscribed_subscription_is_ended`.
  - `subscribing_again_after_unsubscribe_starts_a_new_pending_subscription`.
  - `lookup_finds_the_latest_subscription_to_that_newsletter`.
  - `lookup_reports_expired`.
  - `lookup_of_an_unknown_email_and_of_no_subscription_are_both_not_found`.
  - `removal_ends_it_with_the_admin_as_actor_and_the_reason_in_details`.
  - `removing_another_newsletters_subscription_is_not_found`.
  - `removing_twice_records_one_event`.
  - `the_unsubscribe_link_carries_a_token_that_unsubscribes`.
- [ ] **Step 2: Run** the focused tests. Expect them to fail.
- [ ] **Step 3: Implement.** The in-memory datastore models `end_subscription`'s re-read under its single lock, the same way the existing fake models its guards.
- [ ] **Step 4: Run** `SQLX_OFFLINE=true make test.unit`, then fmt and clippy. All should pass.
- [ ] **Step 5: Commit** with `feat(domain, subscription): unsubscribe, look up and remove subscriptions`.

### Task 4: Postgres: migration and adapter

**Files:**
- Create: `migrations/<ts>_end_subscriptions.sql`
- Modify: `src/lib/outbound/datastore/subscription_datastore.rs`
- Modify: `tests/inbound/http/subscription_datastore.rs`
- Modify: `.sqlx/`

**Interfaces:**
- Consumes: Task 3's port.
- The migration:
  - drops and recreates `subscriptions_status_check` with the five values;
  - adds `ended_at timestamptz NULL` with `CHECK ((status IN ('unsubscribed','removed','closed')) = (ended_at IS NOT NULL))`;
  - adds an index on `subscriptions (newsletter_id, subscriber_id, subscribed_at DESC)` if no existing index covers the latest-lookup.

  The table already has its grants. The table is empty, so no `set_config` is needed.

- [ ] **Step 1: Write the failing integration tests.** They run as the runtime role, use the `pg_stat_activity` lock-wait pattern already used in this file, and assert there are no unmatched changes.
  - `ending_writes_status_and_ended_at_with_one_event`.
  - `ending_an_ended_subscription_writes_nothing`.
  - `confirming_an_unsubscribed_subscription_is_ended`. This drives `update_subscription_status` on an `unsubscribed` row. It must return `ConfirmError::Ended`, not `Ok`. The guarded `UPDATE`'s zero rows must not read as success, so map an ended stored status to `Ended` in its re-read.
  - `an_unsubscribe_waits_for_an_in_flight_confirm_then_wins`: hold Confirm's transaction, then the ending completes after it.
  - `two_concurrent_endings_record_one_event`: an Unsubscribe and a Removal.
  - `the_database_refuses_an_ended_status_without_ended_at`.
  - `latest_by_email_picks_the_newest_subscription`.
- [ ] **Step 2: Run** `SQLX_OFFLINE=true cargo test --locked --test integration subscription_datastore`. Expect it to fail.
- [ ] **Step 3: Implement.** Update every `restore` read so it selects `ended_at`.
- [ ] **Step 4: Run** the tests, then `make db.prepare`, then the full `make test.integration`. All should pass.
- [ ] **Step 5: Commit** with `feat(datastore, subscription): store ended subscriptions`.

### Task 5: Closing at purge

**Files:**
- Modify: `src/lib/outbound/datastore/newsletter_datastore.rs` (`purge`)
- Modify: the newsletter service's in-memory fake
- Modify: `tests/inbound/http/newsletter_datastore.rs`
- Modify: `.sqlx/`

**Interfaces:**
- Consumes: Task 4's columns.
- `purge` runs `UPDATE subscriptions SET status='closed', ended_at=now() WHERE newsletter_id=$1 AND status IN ('pending','confirmed')` after locking the Newsletter row. It puts the count in the `newsletter.purged` event as the detail `closed_subscriptions`. The event is recorded first, so build its details before recording: count, then record, then update, all under the lock. Alternatively, record the event with the count from a `SELECT count(*) … FOR UPDATE`. Either way, the stored count must equal the rows changed.

- [ ] **Step 1: Write the failing tests.**
  - `purging_closes_pending_and_confirmed_subscriptions`: already-ended Subscriptions keep their status and `ended_at`. The event's detail `closed_subscriptions` is right, and there are no unmatched changes.
  - `a_purged_newsletters_subscriber_can_subscribe_to_a_new_newsletter_with_the_same_name`.
  - `an_unsubscribe_racing_a_purge_ends_once`: hold the purge transaction, run Unsubscribe, and it waits. Afterwards the Subscription is `closed`, and no `subscription.unsubscribed` event exists.
- [ ] **Step 2: Run** the tests. Expect them to fail.
- [ ] **Step 3: Implement.** Then run the tests, `make db.prepare`, and the full integration suite. All should pass.
- [ ] **Step 4: Commit** with `feat(datastore, newsletter): close a purged newsletter's subscriptions`.

### Task 6: Public unsubscribe endpoint

**Files:**
- Create: `src/lib/inbound/http/subscriptions/handlers/unsubscribe/{mod.rs, handler.rs, unsubscribe_request_dto.rs}`
- Modify: `src/lib/inbound/http/subscriptions/subscriptions_api.rs`
- Modify: `test_support.rs` (stub the new `SubscriptionServicePort` methods)

**Interfaces:**
- Consumes: Task 3's `unsubscribe`.
- The route is `POST /api/v1/subscriptions/unsubscribe`, registered beside `/confirm` under the same `S`.
- The DTO `{token: String}` turns into an `UnsubscribeToken` through `try_into_domain`. A malformed token answers `404` with the same body as `UnknownToken`, not `400`.
- The response is `200 {newsletter_id, newsletter_name, status}`.
- The Confirm handler maps `ConfirmError::Ended` to `410` with the message "this subscription has ended".

- [ ] **Step 1: Write the failing handler tests.**
  - `unsubscribing_returns_the_newsletter_and_status`.
  - `an_already_ended_subscription_returns_its_status`.
  - `malformed_and_unknown_tokens_are_the_same_404`.
  - `a_get_to_the_unsubscribe_path_does_nothing`: it answers 404 or 405, and the stub records no call.
  - `confirming_an_ended_subscription_is_410`.
- [ ] **Step 2: Run** the tests, then implement, then run `make test.unit`. They should pass.
- [ ] **Step 3: Commit** with `feat(subscriptions): unsubscribe with a token`.

### Task 7: Admin lookup and removal endpoints

**Files:**
- Create: `src/lib/inbound/http/admin/subscriptions/handlers/{lookup_subscription, remove_subscription}/…`
- Modify: `src/lib/inbound/http/admin/admin_api.rs`. `routes` becomes `<A, N, S: SubscriptionServicePort>`.
- Modify: `src/lib/inbound/http/api.rs`, which passes `S` through.

**Interfaces:**
- Consumes: Task 3's `lookup` and `remove`. Use `admin/handlers/caller.rs::authenticate` first.
- Lookup DTO: `{email}` turns into an `EmailAddress`. An invalid email answers `400`.
- Removal DTO: `{reason?}` turns into `Option<RemovalReason>`. Over 500 characters answers `400`.
- Path ids are parsed after authentication. A malformed id answers `404`.
- Status mapping: `Forbidden` is `403` and `NotFound` is `404`. `status` is serialized lowercase, including `expired`.

- [ ] **Step 1: Write the failing handler tests.** Mount the real `ApiV1::scope`, as the existing admin tests do.
  - `lookup_returns_the_subscription`.
  - `lookup_of_an_unknown_email_is_404`.
  - `an_invalid_lookup_email_is_400`.
  - `removal_returns_removed`.
  - `a_too_long_reason_is_400`.
  - `removal_on_another_newsletter_is_404`.
  - `both_routes_without_a_token_are_401`.
- [ ] **Step 2: Run** the tests, then implement, then run `make test.unit`. They should pass.
- [ ] **Step 3: Commit** with `feat(admin, subscriptions): look up and remove subscriptions`.

### Task 8: Wiring, end-to-end tests and docs

**Files:**
- Modify: `src/lib/app/application.rs`. Build `HmacUnsubscribeTokens` from `validated_unsubscribe_secret()`, and pass it and `validated_unsubscribe_url()` to `SubscriptionService::new`. Startup fails on invalid values.
- Create: `tests/inbound/http/unsubscribe.rs`
- Modify: `tests/conf/test_app.rs`, if it overrides subscription settings.
- Modify: `docs/api/README.md` and the Yaak collection.

**Interfaces:**
- Consumes: everything above. The end-to-end tests get a token through the app's own `unsubscribe_link`. Expose it in the harness through a `TestApp::unsubscribe_token(subscription_id)` helper that builds an `HmacUnsubscribeTokens` from the test configuration.

- [ ] **Step 1: Write the failing end-to-end tests.**
  - `a_subscriber_unsubscribes_and_can_subscribe_again`: subscribe, confirm, unsubscribe, check the result is 200 and `unsubscribed`, confirm again and get 410, then subscribe again and get a new Pending Subscription.
  - `an_unsubscribe_survives_a_restore`: unsubscribe while the Newsletter is Deleted, restore it, and the Subscription is still `unsubscribed`.
  - `an_admin_looks_up_and_removes_a_subscriber`: removing twice gives one `subscription.removed` event.
  - `the_whole_flow_leaves_no_unmatched_changes`.
- [ ] **Step 2: Run** the tests, then wire everything up, then run `make ci.check`. It should pass.
- [ ] **Step 3: Update the docs.** In `docs/api/README.md`:
  - document the three endpoints and their status codes;
  - state the two-step rule;
  - list the new settings and `APP_SUBSCRIPTIONS__UNSUBSCRIBE_SECRET_KEY`;
  - note that rotating the key invalidates every link;
  - note that the confirm-on-ended response is `410`.
- [ ] **Step 4: Commit** with `feat(app): wire unsubscribe and removal into the server`.
