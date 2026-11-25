# Publisher Accounts Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Anyone can sign up as a Publisher. They verify their email, get their Profile reviewed by an Admin, then run, and only run, the Newsletters they own. Newsletters gain an owner and an Unpublished state.

**Architecture:**
- Publisher is a third `Role` on the existing Account.
- A `PublisherProfile` beside the Account, in the `access` context, holds the Review Status.
- Newsletters gain `owner_id` and `Unpublished`.
- One permission rule decides who may manage and who may publish.
- Suspension and Account removal unpublish the Publisher's Newsletters in the same transaction.
- Publishers reach the existing Newsletter use cases through a `/publisher` route scope.

**Tech Stack:** Rust 2024, actix-web 4, sqlx 0.9 / Postgres 17. No new crates.

**Spec:** `docs/superpowers/specs/2026-11-24-publisher-accounts-design.md` (approved)

## Global Constraints

**Roles and statuses**
- `Role::Publisher` is stored as `publisher`.
- `AccountStatus::Unverified` is stored as `unverified`. Only Publisher Accounts use it. An `Unverified` login gets the same response as a wrong password.
- Review Status values: `not_submitted`, `awaiting_review`, `verified`, `rejected`, `awaiting_re_review`, `suspended`.
- `NewsletterStatus::Unpublished` is stored as `unpublished`.
- Restore returns a Newsletter to `status_before_delete`.

**Permissions**
- Owner and Admin may manage any Newsletter. A Publisher may manage only Newsletters whose `owner_id` is their own Account.
- A Newsletter the caller may not manage answers `404` on every operation.
- Publishing rights by status:

| Who | Publish | Republish | Unpublish |
|---|---|---|---|
| Owner or Admin | any | any | any |
| `verified` | ✓ | ✓ | ✓ |
| `awaiting_re_review` | | | ✓ |
| `rejected` | | | ✓ |
| `not_submitted`, `awaiting_review` | | | |

- A refusal answers `403` with "your publisher profile must be verified first".
- A `suspended` Publisher is read-only: every write answers `403`.

**Profile fields**
- `display_name`, at most 100 characters. Required.
- `legal_name`, at most 100. Required for review.
- `organisation`, at most 100. Optional.
- `website`, an absolute http(s) URL. Optional.
- `description`, at most 2000. Required for review.
- `country`, ISO 3166-1 alpha-2. Optional.

**Review flow**
- On a `verified` Profile, only a `legal_name` or `organisation` change moves the status to `awaiting_re_review`.
- While `suspended`, such a change sets a `re_review_pending` flag instead.
- Rejection and suspension reasons are required, at most 1000 characters.
- Suspend is allowed from `verified`, `awaiting_re_review` or `rejected`. It stores `status_before_suspend` and unpublishes every Published Newsletter the Publisher owns.
- Reinstate returns the Profile to `status_before_suspend`, or to `awaiting_re_review` if `re_review_pending` is set. Newsletters stay unpublished.
- Removing a Publisher Account unpublishes its Published Newsletters in the same transaction.
- The review queue lists `awaiting_re_review` first, then `awaiting_review`, each oldest first.

**Sign-up and verification**
- Sign-up and resend always answer `202`.
  - Sign-up on an `Unverified` Publisher email re-sends the link.
  - Sign-up on any other existing Account emails "already have an account" and creates nothing.
  - Resend acts only for an `Unverified` Publisher Account.
  - Both share a limit of `publishers.verification_requests_per_period` (3) per `publishers.verification_request_period_minutes` (60) per address.
- The Verification Token is opaque and single-use, stored the same way as Invite Tokens. It expires after `publishers.verification_expiry_hours` (24).
- The verification link is `<publishers.verification_url>?token=…`, or `&token=` if the URL already has a query. The URL must be https in production and has no default.

**Audit**
- New actions: `publisher.signed_up`, `publisher.email_verified`, `publisher.profile_updated` (detail `fields`, never values), `publisher.review_requested`, `publisher.verified`, `publisher.rejected` (detail `reason`), `publisher.suspended` (detail `reason`), `publisher.reinstated`, `newsletter.unpublished` (detail `reason` when it is `suspended` or `owner_removed`).
- `newsletter.published` gains detail `republish: "true"` on republish.
- New tables get `record_change()` triggers that exclude `legal_name` and token hashes.

**Names and slugs** stay globally unique. `409 NameTaken` is an accepted leak.

**AGENTS.md** applies throughout:
- Layering. Domain code uses no sqlx or actix.
- Value objects are parsed at the edge.
- One error enum per operation.
- `ApiV1::scope` app-data types match.
- After a `query!` change, run `make db.prepare` and commit `.sqlx/`.
- Migrations are append-only, carry existing rows forward, grant explicitly, and set `jarida.actor` when changing audited rows.
- CONTEXT.md is updated in the same change.
- Commits follow Conventional Commits.
- `make ci.check` is green before each task's last commit.

## Review Focus

1. **A Publisher suspended mid-request.** A Publisher's publish that races an Admin's suspend must not leave a Newsletter Published. Publish re-checks the Review Status under a `FOR SHARE` lock on the Profile row, and suspend locks it `FOR UPDATE`. Test: `a_publish_racing_a_suspension_leaves_it_unpublished` (Task 6).
2. **A token from before suspension or removal.** A Publisher's still-valid access token must not let a suspended or removed Publisher write. Authentication reloads the standing on every request. Test: `a_suspended_publishers_token_cannot_write` (Task 9).
3. **Admin routes.** A Publisher's token on `/api/v1/admin/...` answers `403`, never `200` and never someone else's data. Test: `publisher_tokens_are_refused_on_admin_routes` (Task 8).
4. **Restore of a Newsletter deleted while Unpublished** returns it Unpublished, not Published. Existing Deleted rows migrate correctly. Tests: `restoring_an_unpublished_newsletter_returns_it_unpublished` (Task 2), and `existing_deleted_rows_keep_their_restore_target` (Task 3).
5. **Sign-up enumeration through timing and email.** The `202` body and headers are identical for a new email and an existing one. Test: `sign_up_responses_are_identical` (Task 8).

---

### Task 1: Publisher roles, statuses and Profile values

**Files:**
- Modify: `src/lib/domain/access/values/{role.rs, account_status.rs}`
- Create: `src/lib/domain/access/values/{review_status.rs, legal_name.rs, organisation.rs, website.rs, country.rs, publisher_description.rs, display_name.rs}`
- Create: `src/lib/domain/access/entities/publisher_profile.rs`
- Modify: `src/lib/domain/audit/audit_event.rs`
- Modify: `CONTEXT.md`

**Interfaces:**
- Produces:
  - `Role::Publisher`. `Role::can_manage_admins()` is false for it. `Role::is_staff() -> bool` is true for Owner and Admin, and replaces `can_manage_newsletters`; update its callers.
  - `AccountStatus::Unverified`.
  - `Account::is_active()` is false while Unverified. `Account::verify_email(&mut self) -> Result<(), NotUnverified>`.
  - `ReviewStatus` with the six values, plus `as_str` and `TryFrom<&str>`.
  - `PublisherProfile { account_id, display_name, legal_name: Option<LegalName>, organisation: Option<Organisation>, website: Option<Website>, description: Option<PublisherDescription>, country: Option<Country>, review_status, status_before_suspend: Option<ReviewStatus>, re_review_pending: bool, review_requested_at: Option<DateTime<Utc>> }`, with:
    - `new(account_id, display_name)`
    - `update(&mut self, ProfileChanges) -> ProfileUpdate { changed_fields: Vec<&'static str>, re_review: bool }`
    - `request_review(&mut self, now) -> Result<(), ReviewRefused>`, where `ReviewRefused::{WrongStatus, Missing(Vec<&'static str>)}`
    - `verify(&mut self)`, `reject(&mut self)` and `reinstate(&mut self)`, each returning `Result<(), WrongStatus>`
    - `suspend(&mut self) -> Result<(), WrongStatus>`
    - `may_publish() -> bool`, `may_unpublish() -> bool`, `may_write() -> bool`, matching the permission table in Global Constraints.
  - `AuditAction` gains the nine `publisher.*` and `newsletter.unpublished` actions.

- [ ] **Step 1: Write the failing tests.**
  - Each value object refuses empty input and input over its limit.
  - `Website` refuses non-http(s) URLs and relative URLs.
  - `Country` accepts `GB` and `KE`, and refuses `gb`, `XX1` and `ZZZ`.
  - `review_statuses_round_trip_as_text`.
  - `requesting_review_needs_legal_name_and_description` (asserts the `Missing` list).
  - `review_can_be_requested_from_not_submitted_or_rejected_only`.
  - `a_legal_name_or_organisation_change_on_a_verified_profile_starts_re_review`.
  - `a_website_change_never_starts_re_review`.
  - `a_change_while_suspended_sets_re_review_pending`.
  - `reinstating_returns_to_the_status_before_suspension`.
  - `reinstating_with_re_review_pending_awaits_re_review`.
  - `suspend_is_allowed_from_verified_re_review_and_rejected_only`.
  - `publishing_rights_follow_the_table`: a table test over all six statuses × publish, unpublish and write.
  - `an_unverified_account_is_not_active`.
  - Audit action string rows.
- [ ] **Step 2: Run** `SQLX_OFFLINE=true cargo test --lib access`. It should fail to compile.
- [ ] **Step 3: Implement.** Add the CONTEXT.md terms and corrections listed in spec § CONTEXT.md.
- [ ] **Step 4: Run** `make test.unit`, fmt and clippy. They should pass.
- [ ] **Step 5: Commit** `feat(domain, access): publisher role, profile and review status`.

### Task 2: Newsletter ownership, Unpublished and the permission rule

**Files:**
- Modify: `src/lib/domain/newsletter/values/newsletter_status.rs`
- Modify: `src/lib/domain/newsletter/entities/newsletter.rs`
- Create: `src/lib/domain/newsletter/permission.rs`
- Modify: `src/lib/domain/access/ports/dto/authenticated_account.rs`
- Modify: `src/lib/domain/newsletter/newsletter_service.rs` and its ports, DTOs, fakes and tests

**Interfaces:**
- Consumes: Task 1's `Role::is_staff` and `PublisherProfile::may_*`.
- Produces:
  - `NewsletterStatus::Unpublished`.
  - Newsletter entity changes:
    - It gains `owner_id: AccountId` and `status_before_delete: Option<NewsletterStatus>`.
    - `unpublish(&mut self, by, now) -> Result<Unpublish, UnpublishRefused>`, where `Unpublish::{Done, AlreadyUnpublished}` and `UnpublishRefused::{NotPublished, Deleted}`.
    - `publish` accepts `Unpublished` and reports `Published { republish: bool }`.
    - `delete` records `status_before_delete`, and `restore` returns to it.
  - `AuthenticatedAccount` gains `publisher: Option<PublisherStanding>`, where `PublisherStanding { review_status: ReviewStatus }`. It is `None` for staff.
  - `permission.rs`:
    - `may_manage(&AuthenticatedAccount, &Newsletter) -> bool`
    - `may_publish(&AuthenticatedAccount) -> bool`
    - `may_unpublish(&AuthenticatedAccount) -> bool`
    - `may_write(&AuthenticatedAccount) -> bool`
  - The service gains `unpublish(&AuthenticatedAccount, &NewsletterId) -> Result<Newsletter, UnpublishError>`, where `UnpublishError::{NotFound, Forbidden, NotPublished, Unknown}`.
  - Every operation answers `NotFound` when `!may_manage`.
  - `create` sets `owner_id` to the caller.
  - `list_for_admins` returns all Newsletters for staff, and only the caller's own for a Publisher.
  - `NewsletterDatastorePort` changes:
    - Its `update` contract also takes the Newsletter's `owner_id` and `status_before_delete` into storage.
    - A new method `publisher_standing_for_update`: publish and unpublish pass the caller's expected standing to `update`, and the datastore re-checks it under lock. `UpdateNewsletterStoreError` gains `StandingChanged`, which the service turns into `Forbidden` after one re-read.

- [ ] **Step 1: Write the failing tests.**
  - `unpublishing_a_published_newsletter_keeps_it_and_hides_it`.
  - `unpublishing_twice_is_already_unpublished`.
  - `unpublishing_a_draft_is_refused`.
  - `republishing_reports_republish`.
  - `restoring_an_unpublished_newsletter_returns_it_unpublished`.
  - `a_publisher_cannot_see_another_publishers_newsletter`: `NotFound` on get, update, publish, unpublish, delete, restore, and each image operation.
  - `an_admin_manages_a_publishers_newsletter`.
  - `a_publisher_lists_only_their_own_newsletters`.
  - `an_unreviewed_publisher_creates_drafts_but_cannot_publish`.
  - `a_re_review_publisher_may_unpublish_but_not_republish`.
  - `a_suspended_publisher_cannot_write`.
  - `a_publish_whose_standing_changed_is_forbidden`: hook the datastore to return `StandingChanged`.
- [ ] **Step 2: Run** the tests. They should fail.
- [ ] **Step 3: Implement.** Thread `publisher: None` through `authenticate` for now; Task 6 loads the real standing. Fix every construction site.
- [ ] **Step 4: Run** `make test.unit`. It should pass.
- [ ] **Step 5: Commit** `feat(domain, newsletter): owners, unpublish and publisher permissions`.

### Task 3: Newsletter storage for owners and Unpublished

**Files:**
- Create: `migrations/<ts>_newsletter_owners_and_unpublish.sql`
- Modify: `src/lib/outbound/datastore/{newsletter_datastore.rs, subscription_datastore.rs}`
- Modify: the newsletter and subscription integration tests, and `.sqlx/`

**Interfaces:**
- Consumes: Task 2's ports.
- The migration:
  - Adds `owner_id uuid NOT NULL REFERENCES accounts(id)`, backfilled from `created_by`, with an index.
  - Adds `status_before_delete text NULL`. For existing `deleted` rows, backfill it to `published` when `published_at` is set and `draft` otherwise. Add a CHECK that it is set exactly when status is `deleted`.
  - Recreates the status CHECK with `unpublished` added.
  - Starts with `set_config('jarida.actor','migration:newsletter_owners_and_unpublish',true)`.
- Public reads (`list_published` and `get_published`) still show `published` only.
- The subscription datastore's `lock_newsletter` maps `unpublished` to a status that makes Subscribe `NewsletterUnavailable`. Confirm, Unsubscribe and Removal stay allowed.
- Unpublish and publish lock the Newsletter `FOR NO KEY UPDATE`, as other Newsletter writes do.
- `publisher_standing_for_update` is a stub returning `None` until Task 6, which owns the Profile table.

- [ ] **Step 1: Write the failing integration tests.**
  - `owners_are_backfilled_from_created_by`.
  - `existing_deleted_rows_keep_their_restore_target`.
  - `the_database_refuses_status_before_delete_on_a_live_row`.
  - `an_unpublished_newsletter_is_hidden_from_public_reads`.
  - `subscribing_to_an_unpublished_newsletter_is_unavailable`.
  - `a_pending_subscriber_of_an_unpublished_newsletter_can_confirm`.
  - `an_unpublish_waits_for_an_in_flight_subscribe`: use the `pg_stat_activity` pattern.
  - `a_publisher_lists_only_their_own`.
  - Each test asserts no unmatched changes.
- [ ] **Step 2: Run** the tests, then implement. Afterwards run `make db.prepare` and the full `make test.integration`.
- [ ] **Step 3: Commit** `feat(datastore, newsletter): store owners and unpublished newsletters`.

### Task 4: Sign-up and email verification (domain)

**Files:**
- Create: `src/lib/domain/access/ports/{publisher_service.rs, publisher_notifier.rs}`
- Create: `src/lib/domain/access/ports/dto/publisher.rs`
- Create: `src/lib/domain/access/values/{verification_token.rs, verification_expiry.rs, verification_request_limit.rs}`
- Create: `src/lib/domain/access/publisher_service.rs`, with in-memory fakes and tests
- Modify: `src/lib/domain/access/ports/access_datastore.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces:
  - `PublisherNotifierPort` methods, each `-> Result<(), anyhow::Error>`:
    - `send_verification(&EmailAddress, &VerificationToken)`
    - `send_already_registered(&EmailAddress)`
    - `send_verified(&EmailAddress)`
    - `send_rejected(&EmailAddress, &Reason)`
    - `send_suspended(&EmailAddress, &Reason)`
    - `send_reinstated(&EmailAddress)`
  - `PublisherServicePort` methods:
    - `sign_up(SignUp { email, display_name }) -> Result<(), SignUpError>`, with `SignUpError::{Unknown}`. Every other outcome is `Ok`.
    - `verify_email(&VerificationToken, Password) -> Result<(), VerifyEmailError>`, with `VerifyEmailError::{UnknownToken, Expired, Unknown}`. It creates the Credential and activates the Account in one transaction (ruling R15: no password at sign-up).
    - `resend_verification(&EmailAddress) -> Result<(), ResendVerificationError>`, with `ResendVerificationError::{Unknown}`.
  - Datastore port additions:
    - `insert_publisher(account, credential, profile, token, event)`
    - `find_account_by_email`, which already exists
    - `find_verification(&token_hash)`
    - `consume_verification(account, event) -> Result<(), ConsumeVerificationError::{AlreadyUsed}>`
    - `count_verification_requests(email, since)`
    - `replace_verification_token(account_id, token)`
  - The verification token is hashed at rest, the same way Invite Tokens are.

- [ ] **Step 1: Write the failing tests.**
  - `sign_up_creates_an_unverified_publisher_and_sends_a_link`, with event `publisher.signed_up` and actor the new Account.
  - `sign_up_with_an_existing_admin_email_creates_nothing_and_warns_that_address`.
  - `sign_up_with_an_unverified_publisher_email_resends_the_link`.
  - `sign_up_and_resend_share_the_limit`: the fourth request within the hour sends nothing and still returns `Ok`.
  - `resend_does_nothing_for_an_active_account`.
  - `verify_email_activates_the_account_once`: a second use is `UnknownToken`.
  - `an_expired_token_is_expired`.
  - `an_unverified_publisher_cannot_log_in`, through the existing `login`.
  - `a_failed_send_does_not_roll_back_sign_up`: the Account exists and resend works. *Ruling for the builder:* a notifier failure is logged, not returned.
- [ ] **Step 2: Run** the tests, then implement. Afterwards run `make test.unit`.
- [ ] **Step 3: Commit** `feat(domain, access): publisher sign-up and email verification`.

### Task 5: Profile and review (domain)

**Files:**
- Modify: `src/lib/domain/access/publisher_service.rs`, `ports/publisher_service.rs`, `ports/access_datastore.rs` and the fakes

**Interfaces:**
- Consumes: Tasks 1 and 4.
- Produces:
  - `get_profile(&AuthenticatedAccount)` and `update_profile(&AuthenticatedAccount, ProfileChanges)`, returning `PublisherProfile` or `ProfileError::{Forbidden, Unknown}`. A no-op update writes nothing.
  - `request_review(&AuthenticatedAccount) -> Result<PublisherProfile, RequestReviewError::{Forbidden, WrongStatus, Missing(Vec<&'static str>), Unknown}>`.
  - Admin operations. All check `is_staff` first and return `Forbidden` otherwise:
    - `review_queue(&AuthenticatedAccount, Page)` and `get_publisher(&AuthenticatedAccount, &AccountId) -> PublisherDetail { profile, email, created_at, newsletters: Vec<NewsletterSummary> }`.
    - `verify`, `reject(reason)`, `suspend(reason)` and `reinstate`, returning `PublisherProfile` or `ReviewError::{Forbidden, NotFound, WrongStatus, Unknown}`.
  - Datastore:
    - `save_profile(profile, event, expected_status)` refuses with `StatusChanged` under the row lock.
    - `suspend_publisher(profile, event) -> Vec<NewsletterId>` unpublishes the Publisher's Published Newsletters in the same transaction.
  - `remove_account` in the admin service: when the Account is a Publisher, the datastore unpublishes its Published Newsletters in the same transaction (see Task 6).
  - `authenticate` now loads `PublisherStanding` for Publisher Accounts.

- [ ] **Step 1: Write the failing tests.**
  - `a_publisher_edits_their_profile_with_an_event_naming_fields_only`.
  - `request_review_moves_to_awaiting_review`.
  - `request_review_lists_missing_fields`.
  - `the_queue_puts_re_reviews_first_then_oldest`.
  - `verify_and_reject_notify_the_publisher`: rejection carries the reason.
  - `a_rejected_publisher_resubmits`.
  - `suspend_unpublishes_their_published_newsletters_and_notifies`.
  - `reinstate_leaves_newsletters_unpublished`.
  - `review_actions_from_the_wrong_status_are_wrong_status`.
  - `a_publisher_cannot_reach_admin_review_operations`.
  - `removing_a_publisher_unpublishes_their_newsletters`.
  - `authenticate_loads_the_publishers_standing`.
- [ ] **Step 2: Run** the tests, then implement. Afterwards run `make test.unit`.
- [ ] **Step 3: Commit** `feat(domain, access): publisher profiles, review and suspension`.

### Task 6: Postgres for Publishers

**Files:**
- Create: `migrations/<ts>_create_publishers.sql`
- Modify: `src/lib/outbound/datastore/{access_datastore.rs, newsletter_datastore.rs}`
- Modify: the access integration tests (new file `tests/inbound/http/publisher_datastore.rs`) and `.sqlx/`

**Interfaces:**
- Consumes: Tasks 3, 4 and 5.
- The migration:
  - Extends the `accounts.role` and `accounts.status` CHECKs with `publisher` and `unverified`.
  - Adds `publisher_profiles`: account FK as primary key, every Profile field, `review_status` with a CHECK, `status_before_suspend`, `re_review_pending`, `review_requested_at`, `created_at` and `updated_at`.
  - Adds `verification_tokens`: hash as primary key, the account FK, `created_at`, `expires_at` and `used_at`.
  - Adds `verification_requests`: email and `requested_at`, indexed for the rolling count.
  - Grants `SELECT, INSERT, UPDATE` to `jarida_app`.
  - Adds `record_change()` triggers that exclude `legal_name`, `token_hash` and `email` where present.
- Lock order for every Publisher write: `audit::record`, then the Profile row `FOR UPDATE`, then the Publisher's Newsletters `FOR NO KEY UPDATE ORDER BY id`.
  - Suspension and removal unpublish inside that transaction. Each Newsletter gets its own `newsletter.unpublished` event with detail `reason`.
  - The Newsletter adapter's `publisher_standing_for_update` (the stub from Task 3) now locks the Profile `FOR SHARE` before the Newsletter row, so a publish racing a suspension serialises.

- [ ] **Step 1: Write the failing integration tests.**
  - `sign_up_stores_an_unverified_account_profile_and_hashed_token`.
  - `a_verification_token_is_single_use`.
  - `the_request_count_is_per_address_and_rolling`.
  - `suspension_unpublishes_in_one_transaction_with_events`.
  - `a_publish_racing_a_suspension_leaves_it_unpublished`: hold suspend, then run publish, using the `pg_stat_activity` pattern.
  - `removing_a_publisher_unpublishes_their_newsletters`.
  - `change_records_never_hold_the_legal_name`.
  - Each test asserts no unmatched changes.
- [ ] **Step 2: Run** the tests, then implement. Afterwards run `make db.prepare` and the full `make test.integration`.
- [ ] **Step 3: Commit** `feat(datastore, access): store publishers and their review`.

### Task 7: Publisher emails

**Files:**
- Modify: `src/lib/outbound/email/{mod.rs, resend_email_sender.rs, log_email_sender.rs}` and their tests

**Interfaces:**
- Consumes: Task 4's `PublisherNotifierPort`.
- Both senders implement every method.
- The verification link appends `?token=` or `&token=` to `publishers.verification_url`, as `invite_link` does.
- Rejection and suspension emails include the reason, HTML-escaped. Subjects contain no user input.

- [ ] **Step 1: Write the failing tests.** Mirror the existing invite sender tests with a wiremock Resend server:
  - `the_verification_email_carries_the_link`
  - `the_already_registered_email_has_no_link`
  - `the_rejection_email_carries_the_escaped_reason`
  - `the_log_sender_logs_without_the_token`
- [ ] **Step 2: Run** the tests, then implement. Afterwards run `make test.unit`.
- [ ] **Step 3: Commit** `feat(email): publisher verification and review emails`.

### Task 8: HTTP, sign-up, profile and Publisher Newsletters

**Files:**
- Create: `src/lib/inbound/http/publishers/` with one folder per use case: `sign_up`, `verify_email`, `resend_verification`, `get_profile`, `update_profile` and `request_review`.
- Create: `src/lib/inbound/http/publisher/newsletters_api.rs`, which mounts the existing Newsletter handlers under `/api/v1/publisher/newsletters`.
- Create: the `unpublish_newsletter` handler, shared by the admin and Publisher scopes.
- Modify: `src/lib/inbound/http/{api.rs, admin/admin_api.rs, test_support.rs}`

**Interfaces:**
- Consumes: Tasks 2, 4 and 5.
- Public routes:
  - `POST /api/v1/publishers/sign-up`, `/verify-email` and `/resend-verification`.
- Publisher routes, which require an authenticated Publisher (any other role answers `403`):
  - `GET` and `PATCH /api/v1/publisher/profile`
  - `POST /api/v1/publisher/profile/review`
  - every `/api/v1/publisher/newsletters/...` route, plus `POST …/{id}/unpublish`
- Admin routes:
  - Add `POST /api/v1/admin/newsletters/{id}/unpublish`.
  - Every existing admin route now requires `is_staff`, so a Publisher gets `403`.
- `ApiV1::scope` gains the Publisher service as another `web::Data<P>` argument.
- Status mapping:
  - The no-leak rule: `NotFound` → `404`.
  - `Forbidden` → `403`.
  - `WrongStatus` → `409`.
  - `Missing` → `400`, listing the fields.
  - `Expired` → `410`.

- [ ] **Step 1: Write the failing handler tests.**
  - `sign_up_responses_are_identical`: compare status, headers (except `date`) and body for a new email and for an existing one.
  - `a_weak_password_at_verify_email_is_400` (sign-up takes no password).
  - `verify_email_maps_unknown_404_and_expired_410`.
  - `profile_routes_need_a_publisher`.
  - `request_review_lists_missing_fields_as_400`.
  - `publisher_tokens_are_refused_on_admin_routes`.
  - `a_publisher_gets_404_for_another_publishers_newsletter`.
  - `unpublish_answers_200_then_200_again`.
  - `unpublishing_a_draft_is_409`.
- [ ] **Step 2: Run** the tests, then implement. Afterwards run `make test.unit`.
- [ ] **Step 3: Commit** `feat(publishers): sign-up, profile and publisher newsletter routes`.

### Task 9: HTTP, admin review

**Files:**
- Create: `src/lib/inbound/http/admin/publishers/` with one folder per use case: `review_queue`, `get_publisher`, `verify`, `reject`, `suspend` and `reinstate`.
- Modify: `admin_api.rs` and `test_support.rs`

**Interfaces:**
- Consumes: Task 5.
- Routes, per spec § Admin review endpoints:
  - `GET /api/v1/admin/publishers?status=&page=&per_page=`, using the existing page bounds
  - `GET /{id}`
  - `POST /{id}/verify`, `/reject`, `/suspend` and `/reinstate`
- `reject` and `suspend` take `{reason}`, which is required and at most 1000 characters; otherwise `400`.
- `GET /{id}` returns the Profile including `legal_name`, the email and `created_at`, and the Newsletters.

- [ ] **Step 1: Write the failing handler tests.**
  - `the_queue_returns_re_reviews_first`.
  - `reject_needs_a_reason`.
  - `actions_from_the_wrong_status_are_409`.
  - `a_publisher_token_is_403_on_review_routes`.
  - `a_suspended_publishers_token_cannot_write`: the stub standing is `suspended`; a Publisher newsletter `PATCH` answers `403`.
- [ ] **Step 2: Run** the tests, then implement. Afterwards run `make test.unit`.
- [ ] **Step 3: Commit** `feat(admin, publishers): review, suspend and reinstate publishers`.

### Task 10: Wiring, settings, end-to-end tests and docs

**Files:**
- Create: `src/lib/app/config/publisher_settings.rs`
- Modify: `settings.rs`, `configuration/{base,local,docker,production}.yaml`, `src/lib/app/application.rs`
- Modify: `tests/conf/test_app.rs`
- Create: `tests/inbound/http/publishers.rs`
- Modify: `docs/api/README.md` and the Yaak collection

**Interfaces:**
- `PublisherSettings`:
  - `verification_expiry_hours` (24)
  - `verification_url`: no default. Validated by the shared `validate_token_url` with the environment, so https is required in production.
  - `verification_requests_per_period` (3)
  - `verification_request_period_minutes` (60)
- local.yaml and docker.yaml carry development URLs.
- `application.rs` builds the Publisher service with the email sender as its notifier, and passes it to `ApiV1::scope`.

- [ ] **Step 1: Write the failing end-to-end tests.** Use the Resend wiremock to capture the verification token.
  - `a_publisher_signs_up_verifies_is_reviewed_and_publishes`: sign up, verify, log in, create a draft, publish answers `403`, submit for review, the Admin rejects with a reason (email captured), edit, resubmit, the Admin verifies, then publish answers `200` and the Newsletter appears in the public list.
  - `re_review_keeps_newsletters_live`: a legal name change moves the Publisher to `awaiting_re_review`, the Newsletter stays public, and republishing a second, unpublished Newsletter answers `403`.
  - `suspension_takes_their_newsletters_down_and_keeps_subscribers`: subscribe and confirm, then suspend. The public get answers `404` and the Subscription is still `confirmed`. Reinstate, republish, and the Newsletter is public again.
  - `publishers_cannot_see_each_other`.
  - `the_whole_flow_leaves_no_unmatched_changes`.
- [ ] **Step 2: Run** the tests, then wire everything up. Afterwards run `make ci.check`.
- [ ] **Step 3: Update the docs.** Cover:
  - every new endpoint and its codes;
  - the Review Status lifecycle;
  - the Unpublished state;
  - the new settings and the `APP_PUBLISHERS__VERIFICATION_URL` variable;
  - the accepted name leak.
- [ ] **Step 4: Commit** `feat(app): wire publisher accounts into the server`.
