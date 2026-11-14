# Admin Authentication, Authorization and Audit Trail Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Admins log in with email and password, the Owner invites and removes Admins, and every Admin action leaves an Audit Event, with database triggers recording changes made behind the app's back, all while the app runs as a database role that cannot tamper with either.

**Architecture:** A new `access` bounded context (`src/lib/domain/access/`) holds Accounts, Credentials, Invites and Sessions behind ports. A shared kernel (`src/lib/domain/shared/`) holds `EmailAddress` and `AccountId`, and an `audit` module (`src/lib/domain/audit/`) holds `AuditEvent`, which every write port takes so the change and its audit row commit together. Postgres adapters hash tokens, write audit rows and tag each transaction for the change triggers; argon2 and JWT sit in outbound adapters; actix handlers are generic over two service ports.

**Tech Stack:** Rust 2024, actix-web 4, sqlx 0.9 (Postgres 17), new crates `argon2`, `jsonwebtoken`, `sha2`, `clap` (derive), `rpassword`. Latest versions compatible with the workspace; `cargo add` picks them.

**Spec:** `docs/superpowers/specs/2026-11-12-admin-auth-design.md`

## Global Constraints

- `domain/` depends only on std, `chrono`, `uuid`, `thiserror`, `anyhow` and validation crates. No `secrecy`, `sha2`, `argon2`, `jsonwebtoken`, `serde_json`, actix or sqlx in `domain/`.
- Every secret type (`Password`, `PasswordHash`, `InviteToken`, `RefreshToken`, `AccessToken`) has a redacted `Debug`, no `Display`, and never appears in logs, errors, Audit Events or Change Records.
- Access token: HS256 JWT, claims `sub`, `sid`, `iat`, `exp`, `iss` = `"jarida"`, `aud` = `"jarida-admin"`. Lifetime `auth.expiration_in_minutes` (15). No role claim.
- Refresh token lifetime `auth.refresh_expiration_in_days` (7), sliding. Invite expiry `auth.invite_expiry_hours` (72). Login limit `auth.login_failures_per_period` (5) per `auth.login_failure_period_minutes` (15), per email address.
- Opaque tokens (Invite, Refresh): 64 lowercase hex characters, stored only as SHA-256 hex digests.
- Passwords: 12 to 128 Unicode characters (`chars().count()`), never trimmed, hashed with argon2id using `password_hashing` (memory 65536 KiB, time 3, parallelism 4), off the async executor.
- `auth.secret_key` has no default in `base.yaml` or `production.yaml`; startup fails if it is missing or shorter than 32 bytes.
- Runtime database role is named exactly `jarida_app`. Migrations `GRANT` to it explicitly; no `ALTER DEFAULT PRIVILEGES`.
- Every application write to an audited table (`accounts`, `credentials`, `invites`) happens in a transaction that also inserts an Audit Event and calls `set_config('jarida.actor', <actor>, true)`.
- Login answers "no such account", "wrong password" and "not Active" identically: `401`, message `invalid email or password`.
- Conventional Commits scoped to the area; `make ci.check` green before the last commit of each task; after any `query!` change run `make db.prepare` and commit `.sqlx/`.

## Review Focus

- **Email case:** an Admin invited as `Ursula@Example.com` logs in as `ursula@example.com`, and inviting `URSULA@example.com` again is a resend, not a second Account. Pinned in Task 7.
- **Malformed `Authorization` headers:** missing, `Basic …`, `Bearer` with no token, lowercase `bearer`, extra spaces. Each is `401`, never `500`; lowercase scheme is accepted (RFC 7235 schemes are case-insensitive). Pinned in Task 11.
- **Forged or stale JWTs:** signed with another key, `alg: none`, expired, wrong `aud`. Each is rejected. Pinned in Task 8.
- **A superseded invite link:** after a resend, the first email's token is refused with the same `400` as an unknown token. Pinned in Task 6.
- **Passwords at the edges:** 128 multi-byte characters accepted, 129 refused, surrounding spaces kept and significant. Pinned in Task 4.

---

## File structure

```
migrations/
  <ts>_grant_runtime_role.sql            Task 1
  <ts>_create_audit_trail.sql            Task 2
  <ts>_create_access_tables.sql          Task 7
scripts/database/postgres/init-db.sh     Task 1 (fix + create jarida_app)
scripts/database/audit/unmatched_changes.sql   Task 2
.make/database.mk                        Tasks 1, 2
src/lib/domain/
  shared/{mod.rs, ids.rs, values/{mod.rs, email.rs}}         Task 3
  audit/{mod.rs, actor.rs, audit_event.rs}                   Task 3
  access/
    entities/{mod.rs, id.rs, account.rs}                     Task 4
    values/{mod.rs, role.rs, account_status.rs, password.rs, password_hash.rs,
            opaque_token.rs, access_token.rs, login_rate_limit.rs,
            invite_expiry.rs, refresh_token_lifetime.rs}     Task 4
    ports/{mod.rs, access_datastore.rs, password_hasher.rs, access_tokens.rs,
           invite_sender.rs, authentication_service.rs, admin_service.rs,
           dto/{mod.rs, login.rs, refresh.rs, accept_invite.rs, admin.rs}}   Task 5
    service.rs (+ #[cfg(test)] in-memory adapters)           Tasks 5, 6
src/lib/outbound/
  datastore/{access_datastore.rs, audit.rs, tokens.rs}       Task 7
  security/{mod.rs, argon2_password_hasher.rs, jwt_access_tokens.rs}   Task 8
  email/{mod.rs, email_sender.rs, log_email_sender.rs, resend_email_sender.rs}   Task 9
src/lib/app/config/{auth_settings.rs, password_hashing_settings.rs, settings.rs}   Task 10
src/lib/inbound/http/
  responses/api_error.rs, api.rs                             Task 11
  auth/{mod.rs, auth_api.rs, bearer_token.rs, handlers/{login,refresh,logout,accept_invite}/...}   Task 11
  admin/{mod.rs, admin_api.rs, handlers/{me,invite_admin,resend_invite,revoke_invite,remove_account,list_accounts}/...}   Task 12
  test_support.rs (#[cfg(test)] unused-service stubs)        Task 11
src/lib/app/{application.rs, cli.rs}, src/bin/server/main.rs   Task 13
tests/conf/{test_db.rs, test_app.rs}                         Task 1
tests/inbound/http/{database_roles.rs, audit_trail.rs, access_datastore.rs, admin_auth.rs}   Tasks 1, 2, 7, 13
CONTEXT.md, AGENTS.md                                        Tasks 1, 4
```

---

### Task 1: Runtime database role and test harness

**Files:**
- Modify: `scripts/database/postgres/init-db.sh` (line 25 curly quote; then create the role)
- Modify: `compose.yaml`, `.env.example`, `configuration/base.yaml`, `.make/database.mk`, `AGENTS.md` (Database section)
- Create: `migrations/<ts>_grant_runtime_role.sql` (via `make db.migrate.add MIGRATION_NAME=grant_runtime_role`)
- Modify: `tests/conf/test_db.rs`, `tests/conf/test_app.rs`
- Create: `tests/inbound/http/database_roles.rs` (register in `tests/inbound/http/mod.rs`)

**Interfaces:**
- Produces: `TestDb::pool() -> PgPool` stays and now connects as the **owner** (superuser). New `TestDb::runtime_pool() -> PgPool` connects as `jarida_app`. `TestDb::db_settings()` returns the **runtime** settings, so `spawn_app()` runs the app as `jarida_app`.
- Produces: `configuration/base.yaml` `database.username: jarida_app`, `database.password: jarida-app-pass`.

- [ ] **Step 1: Write the failing test** `the_runtime_role_cannot_delete_subscribers` and `the_runtime_role_cannot_create_tables` in `tests/inbound/http/database_roles.rs`: with `spawn_db()`, run `DELETE FROM subscribers` and `CREATE TABLE t(id int)` on `runtime_pool()`; assert each fails with SQLSTATE `42501`. Also `the_owner_pool_can_read_every_table`: `SELECT count(*) FROM subscriptions` on `pool()` succeeds.
- [ ] **Step 2: Run** `cargo test --test integration database_roles` and see it fail (`runtime_pool` not defined).
- [ ] **Step 3: Harness.** In `spawn_db()`: start `Postgres::default().with_tag("17-alpine")` with user `postgres` / password `postgres` (owner); connect `pool()` as that user; run `CREATE ROLE jarida_app LOGIN PASSWORD '<database.password from config>'` (role name from `database.username`; fail the test setup if it is not `jarida_app`); migrate on the owner pool; build runtime settings from config with the container host/port.
- [ ] **Step 4: Migration** `grant_runtime_role.sql`: `GRANT USAGE ON SCHEMA public TO jarida_app; GRANT SELECT, INSERT, UPDATE ON subscribers, subscriptions TO jarida_app; GRANT SELECT, INSERT ON subscription_tokens TO jarida_app;`. Header comment: the role is created by provisioning, not by migrations.
- [ ] **Step 5: Provisioning.** Fix line 25 of `init-db.sh` (`"${POSTGRES_HOST:=localhost}"`) and append a `psql -v ON_ERROR_STOP=1` block that creates `jarida_app` with `RUNTIME_DATABASE_PASSWORD` (default `jarida-app-pass`) if it does not exist. `compose.yaml`: pass `RUNTIME_DATABASE_PASSWORD`. `.env.example`: `APP_DATABASE__USERNAME=jarida_app`, `APP_DATABASE__PASSWORD=jarida-app-pass`; `DATABASE_URL` stays the owner. `.make/database.mk`: comment that `DATABASE_URL` is the owner role.
- [ ] **Step 6: Verify** `bash -n scripts/database/postgres/init-db.sh` exits 0, and `make test.integration` passes (every existing test now runs the app as `jarida_app`).
- [ ] **Step 7: AGENTS.md** Database section: two roles; migrations grant explicitly to `jarida_app`; a new table without a grant fails the integration tests.
- [ ] **Step 8: Commit** `feat(database): run the app as a restricted jarida_app role`.

---

### Task 2: Audit trail schema and detection

**Files:**
- Create: `migrations/<ts>_create_audit_trail.sql`
- Create: `scripts/database/audit/unmatched_changes.sql`
- Modify: `.make/database.mk` (target `db.audit.unmatched`)
- Create: `tests/inbound/http/audit_trail.rs`

**Interfaces:**
- Produces: tables `audit_events`, `change_records` with the columns in the spec's Data model; function `record_change()`; trigger `audit_events_tampering`. Later migrations attach `record_change('<excluded>', ...)` to their tables.

- [ ] **Step 1: Write failing tests** in `audit_trail.rs`:
  - `runtime_role_cannot_rewrite_audit_events`: as `runtime_pool()`, `INSERT` an audit event succeeds; `UPDATE audit_events SET action = 'x'`, `DELETE FROM audit_events`, `TRUNCATE audit_events` each fail `42501`.
  - `runtime_role_cannot_touch_change_records`: `SELECT` and `INSERT` on `change_records` fail `42501`; `ALTER TABLE audit_events DISABLE TRIGGER ALL` fails `42501`.
  - `tampering_with_an_audit_event_is_recorded`: as owner, insert then `UPDATE` an audit event; `change_records` has one row with `table_name = 'audit_events'`, `operation = 'UPDATE'`, `db_user = 'postgres'`.
  - `a_change_with_no_audit_event_is_reported`: as owner, update an audit event in a transaction that inserts no audit event; `scripts/database/audit/unmatched_changes.sql` returns that change.
  - `a_change_with_an_audit_event_is_not_reported`: as owner, in one transaction insert an audit event and update another; the query returns nothing for that transaction.
  - `migration_changes_are_not_reported`: as owner, `SELECT set_config('jarida.actor', 'migration:test', true)` then update an audit event in the same transaction; the query returns nothing.
- [ ] **Step 2: Run** `cargo test --test integration audit_trail`; it fails (no tables).
- [ ] **Step 3: Migration.** `audit_events` and `change_records` as the spec specifies (`transaction_id xid8 NOT NULL DEFAULT pg_current_xact_id()`, CHECKs on `actor_kind` and `operation`, index on `transaction_id` in both). The trigger function, exactly:

```sql
CREATE FUNCTION record_change() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE
    excluded text[] := TG_ARGV;
    old_row jsonb;
    new_row jsonb;
BEGIN
    IF TG_OP <> 'INSERT' THEN old_row := to_jsonb(OLD) - excluded; END IF;
    IF TG_OP <> 'DELETE' THEN new_row := to_jsonb(NEW) - excluded; END IF;
    INSERT INTO change_records(table_name, operation, row_id, old_row, new_row,
                               db_user, application_name, client_addr, app_actor)
    VALUES (TG_TABLE_NAME, TG_OP, coalesce(new_row, old_row) ->> 'id', old_row, new_row,
            session_user, current_setting('application_name', true), inet_client_addr(),
            nullif(current_setting('jarida.actor', true), ''));
    RETURN NULL;
END $$;
```

  Then `CREATE TRIGGER audit_events_tampering AFTER UPDATE OR DELETE ON audit_events FOR EACH ROW EXECUTE FUNCTION record_change();` and `GRANT SELECT, INSERT ON audit_events TO jarida_app;` (nothing on `change_records`).
- [ ] **Step 4: Detection query** in `unmatched_changes.sql`: the spec's query. `make db.audit.unmatched` runs it with `psql "$(DATABASE_URL)" -f ...`. Add to the AGENTS.md Database section: a migration that changes rows in an audited table starts with `SELECT set_config('jarida.actor', 'migration:<name>', true);`.
- [ ] **Step 5: Run** the tests; they pass.
- [ ] **Step 6: Commit** `feat(audit): add audit events, change records and the unmatched-change query`.

---

### Task 3: Shared kernel and audit domain types

**Files:**
- Create: `src/lib/domain/shared/{mod.rs, ids.rs, values/mod.rs, values/email.rs}`
- Modify: `src/lib/domain/newsletter/values/email.rs` (becomes `pub use crate::domain::shared::values::email::{EmailAddress, EmailAddressError};`), `src/lib/domain/newsletter/entities/id.rs` (uses the shared `define_id!`), `src/lib/domain/mod.rs`
- Create: `src/lib/domain/audit/{mod.rs, actor.rs, audit_event.rs}`

**Interfaces:**
- Produces: `crate::domain::shared::ids::{define_id, AccountId}` (`define_id!` is `#[macro_export]`-free: `pub(crate) use`).
- Produces in `domain::audit`:
  - `enum Actor { Account(AccountId), Cli { os_user: String } }`, `fn kind(&self) -> &'static str` (`"account"`/`"cli"`), `fn as_setting(&self) -> String` (`"account:<uuid>"` / `"cli:<os_user>"`).
  - `enum AuditAction { OwnerCreated, AccountInvited, InviteResent, InviteRevoked, AccountActivated, AccountRemoved, PasswordReset, SessionStarted, SessionEnded, SessionRevoked }`, `fn as_str(&self) -> &'static str` returning `account.owner_created`, `account.invited`, `account.invite_resent`, `account.invite_revoked`, `account.activated`, `account.removed`, `account.password_reset`, `session.started`, `session.ended`, `session.revoked`.
  - `struct Resource { kind: &'static str, id: String }` with `Resource::account(&AccountId)`, `Resource::session(&Uuid)`.
  - `struct AuditEvent { occurred_at: DateTime<Utc>, actor: Actor, action: AuditAction, resource: Resource, details: BTreeMap<String, String> }` with `AuditEvent::now(actor, action, resource) -> Self`, `with_detail(self, key: &str, value: impl Into<String>) -> Self`, and getters.

- [ ] **Step 1: Write failing tests** in `actor.rs`/`audit_event.rs`: `actor_settings_name_the_kind_and_id`, `every_action_has_a_dotted_name` (all ten strings above), `details_are_kept_in_key_order`.
- [ ] **Step 2: Run** `cargo test --lib audit`; fails.
- [ ] **Step 3: Implement** the move and the types. Newsletter code keeps compiling unchanged through the re-export.
- [ ] **Step 4: Run** `make test.unit`; passes.
- [ ] **Step 5: Commit** `refactor(domain): add a shared kernel and audit event types`.

---

### Task 4: Access value objects, Account entity and glossary

**Files:**
- Create: everything under `src/lib/domain/access/entities/` and `src/lib/domain/access/values/`, `src/lib/domain/access/mod.rs`
- Modify: `src/lib/domain/mod.rs`, `CONTEXT.md`

**Interfaces:**
- Produces (`access::entities::id`): `define_id!(SessionId)`, `define_id!(InviteId)`.
- Produces (`access::values`):
  - `enum Role { Owner, Admin }`: `as_str`, `TryFrom<&str>`, `fn can_manage_admins(&self) -> bool` (Owner only).
  - `enum AccountStatus { Invited, Active, Removed }`: `as_str`, `TryFrom<&str>`.
  - `struct Password` — `Password::new(raw: &str) -> Result<Password, PasswordError>`, `fn expose(&self) -> &str`. `enum PasswordError { TooShort { min: usize }, TooLong { max: usize } }` with min 12, max 128.
  - `struct PasswordHash` — `PasswordHash::new(phc: String) -> Self`, `as_ref() -> &str`.
  - `opaque_token.rs`: a private macro generating `InviteToken` and `RefreshToken`, each with `generate() -> Self` (two `Uuid::new_v4().simple()` strings concatenated: 64 hex chars, 244 random bits), `new(raw: &str) -> Result<Self, OpaqueTokenError>` (exactly 64 chars of `[0-9a-f]`), `as_ref() -> &str`.
  - `struct AccessToken` — `new(String)`, `as_ref()`; `struct IssuedAccessToken { pub token: AccessToken, pub expires_in_seconds: u64 }`.
  - `struct LoginRateLimit` — `new(failures: u32, period_minutes: u32) -> Result<Self, LoginRateLimitError>`, `fn next_allowed_at(&self, failures: &[DateTime<Utc>], now: &DateTime<Utc>) -> Option<DateTime<Utc>>` with the same semantics as `ConfirmationRequestLimit::next_allowed_at`; `fn period_start(&self, now) -> DateTime<Utc>`.
  - `struct InviteExpiry` — `from_hours(u32) -> Result<Self, InviteExpiryError>`, `expires_at(&self, issued: &DateTime<Utc>) -> DateTime<Utc>`.
  - `struct RefreshTokenLifetime` — `from_days(u32) -> Result<Self, RefreshTokenLifetimeError>`, `expires_at(&self, issued: &DateTime<Utc>) -> DateTime<Utc>`.
- Produces (`access::entities::account`): `struct Account { id: AccountId, email: EmailAddress, role: Role, status: AccountStatus }` with
  - `Account::owner(email) -> Self` (new id, Owner, Active), `Account::invited_admin(email) -> Self` (new id, Admin, Invited), `Account::restore(id, email, role, status) -> Self`
  - `fn activate(&mut self) -> Result<(), AccountNotInvited>` (Invited → Active only)
  - `fn reinvite(&mut self) -> Result<(), AccountAlreadyActive>` (Invited stays Invited, Removed → Invited, Active refused)
  - `fn remove(&mut self)` (any → Removed)
  - `fn is_active(&self) -> bool`, getters.

- [ ] **Step 1: Write failing tests** (one `#[cfg(test)]` per file):
  - `password.rs`: `twelve_characters_is_enough`, `eleven_characters_is_too_short` (`TooShort { min: 12 }`), `one_hundred_and_twenty_eight_multibyte_characters_are_allowed` (`"é".repeat(128)`), `one_hundred_and_twenty_nine_are_too_long` (`TooLong { max: 128 }`), `surrounding_spaces_are_kept` (`Password::new("  correct horse  ").unwrap().expose() == "  correct horse  "`), `debug_does_not_reveal_the_password`.
  - `opaque_token.rs`: `generated_tokens_are_64_lowercase_hex`, `generated_tokens_differ`, `malformed_tokens_are_rejected` (63 chars, 65 chars, uppercase, `g`), `debug_does_not_reveal_the_token` — for both token types.
  - `role.rs`: `only_owners_manage_admins`; `account_status.rs` and `role.rs`: string round-trips and unknown strings rejected.
  - `login_rate_limit.rs`: `five_failures_in_fifteen_minutes_blocks_until_the_oldest_leaves` (5 failures at now−10m…now−6m → `Some(now−10m + 15m)`), `four_failures_are_allowed`, `zero_is_refused`.
  - `invite_expiry.rs`: `an_invite_expires_72_hours_after_issue`; `refresh_token_lifetime.rs`: `seven_days`.
  - `account.rs`: `an_invited_admin_activates`, `an_active_account_cannot_be_activated_again`, `a_removed_admin_can_be_reinvited`, `an_active_admin_cannot_be_reinvited`, `removing_makes_any_account_removed`, `only_active_accounts_are_active`.
- [ ] **Step 2: Run** `cargo test --lib access`; fails.
- [ ] **Step 3: Implement** the types above.
- [ ] **Step 4: Run** `make test.unit`; passes.
- [ ] **Step 5: CONTEXT.md.** Add an "Access" section with Account, Owner, Admin (moved and redefined: runs the Newsletters; is an Account), Account Status (Invited, Active, Removed), Credential, Invite, Invite Token, Session, Actor, Audit Event, Change Record — the definitions and _Avoid_ lists from the spec's Domain language. Keep the existing Newsletter wording otherwise; project 2 changes it.
- [ ] **Step 6: Commit** `feat(domain, access): add access value objects and the Account entity`.

---

### Task 5: Access ports and the authentication half of the service

**Files:**
- Create: `src/lib/domain/access/ports/**`, `src/lib/domain/access/service.rs`

**Interfaces:**
- Produces `AccessDatastorePort: Send + Sync + Clone + 'static`. Every method is `fn …(&self, …) -> impl Future<Output = Result<…, anyhow::Error>> + Send` unless noted. Writes that take an `&AuditEvent` persist it in the same transaction and tag the transaction with its actor.
  - `find_account_by_email(&EmailAddress) -> Option<Account>` (case-insensitive)
  - `find_account(&AccountId) -> Option<Account>`
  - `find_password_hash(&AccountId) -> Option<PasswordHash>`
  - `list_accounts() -> Vec<Account>`
  - `insert_owner(&Account, &PasswordHash, &AuditEvent) -> Result<(), InsertOwnerError>`; `enum InsertOwnerError { EmailTaken, Unknown(anyhow::Error) }`
  - `save_invite(&Account, &InviteToken, invited_by: &AccountId, expires_at: DateTime<Utc>, &AuditEvent)`: upserts the Account (status Invited), revokes its usable Invites, inserts the new one.
  - `revoke_invites(&AccountId, &AuditEvent)`
  - `find_usable_invite(&InviteToken, now: DateTime<Utc>) -> Option<(InviteId, Account)>`
  - `accept_invite(InviteId, &Account, &PasswordHash, &AuditEvent) -> Result<(), AcceptInviteStoreError>`: marks the Invite used **only if still usable**, stores the password Credential, stores the Account (Active). `enum AcceptInviteStoreError { NoLongerUsable, Unknown(anyhow::Error) }`
  - `remove_account(&Account, &AuditEvent) -> Result<(), RemoveAccountStoreError>`: stores Removed, revokes its Sessions and Invites. MUST lock all Active Owner rows and refuse with `RemoveAccountStoreError::LastOwner` if no other Active Owner would remain. `enum RemoveAccountStoreError { LastOwner, Unknown(anyhow::Error) }`
  - `set_password(&AccountId, &PasswordHash, &AuditEvent)`: replaces the password Credential and revokes every Session of the Account.
  - `record_login_attempt(&EmailAddress, succeeded: bool, at: DateTime<Utc>, prune_before: DateTime<Utc>)`
  - `find_login_failures(&EmailAddress, since: DateTime<Utc>) -> Vec<DateTime<Utc>>`
  - `start_session(&AccountId, &SessionId, &RefreshToken, expires_at: DateTime<Utc>, &AuditEvent)`
  - `find_refresh_token(&RefreshToken) -> Option<StoredRefreshToken>`; `struct StoredRefreshToken { pub session_id: SessionId, pub account_id: AccountId, pub expires_at: DateTime<Utc>, pub replaced: bool, pub revoked: bool }`
  - `rotate_refresh_token(old: &RefreshToken, new: &RefreshToken, expires_at: DateTime<Utc>) -> RotateOutcome`; `enum RotateOutcome { Rotated, NotCurrent }` — atomic: `NotCurrent` when `old` was already replaced or revoked by the time of the update.
  - `revoke_session(&SessionId, &AuditEvent)`
  - `find_live_session_account(&SessionId) -> Option<Account>`: the Session's Account when the Session is not revoked.
- Produces `PasswordHasherPort`: `hash(&Password) -> Future<Result<PasswordHash, anyhow::Error>>`; `verify(&Password, Option<&PasswordHash>) -> Future<Result<bool, anyhow::Error>>` — with `None` it MUST verify against a fixed dummy hash and return `false`, so time does not reveal a missing account.
- Produces `AccessTokensPort`: `issue(&AccountId, &SessionId, now: DateTime<Utc>) -> Result<IssuedAccessToken, anyhow::Error>`; `verify(&str, now: DateTime<Utc>) -> Result<AccessClaims, InvalidAccessToken>`; `struct AccessClaims { pub account_id: AccountId, pub session_id: SessionId }`; `struct InvalidAccessToken` (unit error).
- Produces `InviteSenderPort`: `send_invite(&EmailAddress, &InviteToken) -> Future<Result<(), anyhow::Error>>`.
- Produces DTOs: `LoginRequest::new(EmailAddress, Password)`; `IssuedTokens { pub access: IssuedAccessToken, pub refresh: RefreshToken }`; `AuthenticatedAccount { pub account: Account, pub session_id: SessionId }` with `fn actor(&self) -> Actor`; `AcceptInviteRequest::new(InviteToken, Password)`.
- Produces errors (thiserror, each with `Unknown(#[from] anyhow::Error)`): `LoginError { InvalidCredentials, TooManyAttempts { retry_at: DateTime<Utc> } }`, `RefreshError { InvalidRefreshToken }`, `LogoutError {}`, `AuthenticateError { Unauthenticated }`, `AcceptInviteError { InvalidInvite }`. `InvalidCredentials` displays `invalid email or password`.
- Produces `AuthenticationServicePort`: `login(&LoginRequest) -> Result<IssuedTokens, LoginError>`, `refresh(&RefreshToken) -> Result<IssuedTokens, RefreshError>`, `logout(&RefreshToken) -> Result<(), LogoutError>`, `authenticate(bearer: &str) -> Result<AuthenticatedAccount, AuthenticateError>`, `accept_invite(&AcceptInviteRequest) -> Result<(), AcceptInviteError>`.
- Produces `AccessService<D: AccessDatastorePort, H: PasswordHasherPort, T: AccessTokensPort, I: InviteSenderPort>` with `AccessService::new(datastore, hasher, tokens, invites, login_limit: LoginRateLimit, invite_expiry: InviteExpiry, refresh_lifetime: RefreshTokenLifetime)`.

- [ ] **Step 1: Test adapters.** In `service.rs` `#[cfg(test)]`: `InMemoryAccessDatastore` (Mutex-held accounts, hashes, invites, sessions, refresh tokens, login attempts, and a `Vec<AuditEvent>` it appends to on every audited write, exposed as `audit()`), `PlainHasher` (`hash` = `"hash:" + password`, `verify(None)` = false), `FakeTokens` (token = `"<account>.<session>"`, `verify` parses it; `"bad"` → `InvalidAccessToken`), `RecordingInviteSender` (records `(email, token)`; a `failing()` variant).
- [ ] **Step 2: Write failing tests** (service `#[cfg(test)]`):
  - `login_with_the_right_password_starts_a_session` — tokens returned, one `session.started` audit event with the Account as actor.
  - `login_with_a_wrong_password_is_invalid_credentials`, `login_for_an_unknown_email_is_invalid_credentials_and_still_verifies` (hasher saw a `verify(_, None)` call), `login_for_an_invited_or_removed_account_is_invalid_credentials`.
  - `the_sixth_failure_within_fifteen_minutes_is_too_many_attempts` — `TooManyAttempts { retry_at }` with `retry_at` = first failure + 15 min, and the hasher is **not** called for the sixth.
  - `refresh_rotates_the_token` — new refresh token differs, old one now `replaced`.
  - `presenting_a_replaced_refresh_token_revokes_the_session` — `InvalidRefreshToken`, the Session is revoked, a `session.revoked` event with detail `reason = refresh_token_reuse`, and the newer token is refused afterwards too.
  - `refresh_for_a_removed_account_is_invalid`, `an_expired_refresh_token_is_invalid`.
  - `logout_revokes_the_session` (`session.ended`), `logout_with_an_unknown_token_is_ok`.
  - `authenticate_returns_the_active_account`, `authenticate_refuses_a_revoked_session`, `authenticate_refuses_a_removed_account`, `authenticate_refuses_a_bad_token`.
- [ ] **Step 3: Run** `cargo test --lib access::service`; fails.
- [ ] **Step 4: Implement** the ports and the `AuthenticationServicePort` methods except `accept_invite` (Task 6). Login order: limit check → find account → hash lookup → `verify` → record attempt (`prune_before` = `period_start`) → refuse unless Active → start session.
- [ ] **Step 5: Run** `make test.unit`; passes.
- [ ] **Step 6: Commit** `feat(domain, access): add access ports and login, refresh, logout and authenticate`.

---

### Task 6: The admin half of the service

**Files:**
- Modify: `src/lib/domain/access/ports/admin_service.rs`, `ports/dto/admin.rs`, `ports/dto/accept_invite.rs`, `service.rs`

**Interfaces:**
- Consumes: Task 5's ports, test adapters and `AccessService`.
- Produces requests: `CreateOwnerRequest::new(EmailAddress, Password, os_user: String)`, `ResetPasswordRequest::new(EmailAddress, Password, os_user: String)`.
- Produces errors (each with `Unknown(#[from] anyhow::Error)`): `CreateOwnerError { AccountExists }`, `ResetPasswordError { NoActiveAccount }`, `InviteAdminError { Forbidden, AlreadyActive, NotFound }`, `RevokeInviteError { Forbidden, NotFound }`, `RemoveAccountError { Forbidden, NotFound, LastOwner }`, `ListAccountsError { Forbidden }`.
- Produces `AdminServicePort` (implemented by `AccessService`):
  - `create_owner(&CreateOwnerRequest) -> Result<Account, CreateOwnerError>` — actor `Cli`.
  - `reset_password(&ResetPasswordRequest) -> Result<(), ResetPasswordError>` — actor `Cli`; Active Accounts only.
  - `invite_admin(&AuthenticatedAccount, &EmailAddress) -> Result<Account, InviteAdminError>`
  - `resend_invite(&AuthenticatedAccount, &AccountId) -> Result<(), InviteAdminError>`
  - `revoke_invite(&AuthenticatedAccount, &AccountId) -> Result<(), RevokeInviteError>`
  - `remove_account(&AuthenticatedAccount, &AccountId) -> Result<(), RemoveAccountError>`
  - `list_accounts(&AuthenticatedAccount) -> Result<Vec<Account>, ListAccountsError>`
- Completes `AuthenticationServicePort::accept_invite`.

- [ ] **Step 1: Write failing tests:**
  - `create_owner_makes_an_active_owner_with_a_cli_audit_event`; `create_owner_for_a_taken_email_is_account_exists`.
  - `reset_password_replaces_the_password_and_ends_every_session`; `reset_password_for_an_invited_account_is_no_active_account`.
  - `an_admin_cannot_invite_resend_revoke_remove_or_list` — each returns `Forbidden` and writes nothing.
  - `inviting_a_new_email_creates_an_invited_admin_and_sends_the_token` — `account.invited` event, sender got the email and a token, the Invite expires 72 h after now.
  - `inviting_an_invited_email_resends`; `inviting_an_active_email_is_already_active`; `inviting_a_removed_email_reinvites_the_same_account` (same `AccountId`).
  - `resending_supersedes_the_first_token` — accepting with the first token is `InvalidInvite`, the second works. *(Review Focus)*
  - `revoking_leaves_the_account_invited_with_no_usable_invite`.
  - `accepting_activates_the_account_and_sets_the_password` — `account.activated` with the invitee as actor; the Invite cannot be used again.
  - `an_expired_invite_is_invalid`; `an_unknown_invite_is_invalid`.
  - `removing_an_admin_revokes_their_sessions_and_invites` — `authenticate` with their old access token is `Unauthenticated` afterwards.
  - `the_last_owner_cannot_be_removed` — `LastOwner`.
  - `a_failed_invite_email_leaves_the_invite_resendable` — with `failing()` sender, `invite_admin` returns `Unknown`, the Account exists as Invited, and `resend_invite` then succeeds with a working sender.
- [ ] **Step 2: Run** `cargo test --lib access::service`; fails.
- [ ] **Step 3: Implement.** Permission checks use `Role::can_manage_admins()` on `AuthenticatedAccount.account`. Commit-then-send lives in one private method, `fn issue_invite(&self, …)`, which every invite path calls; that method is what an outbox relay replaces later.
- [ ] **Step 4: Run** `make test.unit`; passes.
- [ ] **Step 5: Commit** `feat(domain, access): add owner, invite, removal and password reset operations`.

---

### Task 7: Postgres access datastore

**Files:**
- Create: `migrations/<ts>_create_access_tables.sql`
- Create: `src/lib/outbound/datastore/{access_datastore.rs, audit.rs, tokens.rs}`; modify `outbound/datastore/mod.rs`
- Create: `tests/inbound/http/access_datastore.rs`
- Update: `.sqlx/`

**Interfaces:**
- Consumes: `AccessDatastorePort` (Task 5), `AuditEvent` (Task 3).
- Produces: `AccessDatastore::new(PostgresClient) -> Self`; `pub(crate) async fn audit::record(tx: &mut Transaction<'_, Postgres>, event: &AuditEvent) -> anyhow::Result<()>` (calls `set_config('jarida.actor', actor.as_setting(), true)`, then inserts; reused by project 2); `pub(crate) fn tokens::digest(raw: &str) -> String` (SHA-256, lowercase hex).

- [ ] **Step 1: Migration.** Tables from the spec's Data model plus `sessions(id uuid PK, account_id uuid NOT NULL REFERENCES accounts, created_at, revoked_at NULL)`; `refresh_tokens.session_id` references `sessions`. `accounts`: unique index on `lower(email)`. `credentials`: partial unique `(account_id) WHERE kind = 'password'`, CHECK `kind <> 'password' OR password_hash IS NOT NULL`. Triggers: `record_change()` on `accounts`; `record_change('password_hash')` on `credentials`; `record_change('token_hash')` on `invites`. Grants: `SELECT, INSERT, UPDATE` on `accounts, credentials, invites, sessions, refresh_tokens`; `SELECT, INSERT, DELETE` on `login_attempts`.
- [ ] **Step 2: Write failing tests** (real Postgres, via `AccessDatastore::new` on a `PostgresClient` built from `db_settings()`, i.e. the runtime role):
  - `an_owner_and_their_audit_event_commit_together`; `a_failed_write_leaves_no_audit_event` (insert an owner whose email is taken → `EmailTaken`, no new `audit_events` row).
  - `email_lookup_ignores_case` — saved as `Ursula@Example.com`, found as `ursula@example.com`, and `insert_owner` for `URSULA@example.com` is `EmailTaken`. *(Review Focus)*
  - `tokens_are_stored_hashed` — after `save_invite` and `start_session`, no column of `invites` or `refresh_tokens` equals the raw token; `token_hash` equals `tokens::digest(raw)`.
  - `change_records_exclude_secrets` — after `insert_owner` (CLI actor) and `save_invite` (Owner actor), the `credentials` Change Record's `new_row` has no `password_hash` key and the `invites` one has no `token_hash` key; the owner's rows carry `app_actor = 'cli:<os_user>'` and the invite's `app_actor = 'account:<owner id>'`.
  - `writes_through_the_datastore_are_never_unmatched` — after a full sequence (owner, invite, accept, remove), `unmatched_changes.sql` returns nothing.
  - `rotation_is_atomic` — two concurrent `rotate_refresh_token` calls with the same old token: exactly one `Rotated`, one `NotCurrent`.
  - `removing_the_last_active_owner_is_refused` — and with two Active Owners, removing one succeeds.
  - `accepting_a_used_invite_is_no_longer_usable`.
- [ ] **Step 3: Run** `cargo test --test integration access_datastore`; fails.
- [ ] **Step 4: Implement** `AccessDatastore`. Each audited write: `begin` → lock where the port says → write → `audit::record` → `commit`. `remove_account` takes `SELECT … FROM accounts WHERE role = 'owner' AND status = 'active' FOR UPDATE` before counting.
- [ ] **Step 5: Run** the tests; pass. Run `make db.prepare`.
- [ ] **Step 6: Commit** `feat(datastore, access): store accounts, invites and sessions with audit events` (include `.sqlx/`).

---

### Task 8: Password hashing and access token adapters

**Files:**
- Create: `src/lib/outbound/security/{mod.rs, argon2_password_hasher.rs, jwt_access_tokens.rs}`; modify `src/lib/outbound/mod.rs`, `Cargo.toml`

**Interfaces:**
- Consumes: `PasswordHasherPort`, `AccessTokensPort` (Task 5).
- Produces: `Argon2PasswordHasher::new(memory_kib: u32, iterations: u32, parallelism: u32) -> anyhow::Result<Self>` (builds the dummy hash once, at construction); `JwtAccessTokens::new(secret: SecretString, lifetime: TimeDelta) -> Self`.

- [ ] **Step 1: Write failing tests:**
  - argon2: `a_hash_verifies_its_password`, `a_hash_refuses_another_password`, `the_hash_is_argon2id_with_the_configured_cost` (PHC string starts `$argon2id$v=19$m=65536,t=3,p=4$`), `verifying_without_a_hash_is_false`. Use cost `m=8,t=1,p=1` in all but the cost test.
  - jwt: `an_issued_token_verifies_to_its_claims`, `expires_in_is_the_lifetime_in_seconds` (900 for 15 min), and refusals *(Review Focus)*: `a_token_signed_with_another_key_is_refused`, `an_unsigned_alg_none_token_is_refused`, `an_expired_token_is_refused` (verify at `iat + 16 min`), `a_token_for_another_audience_is_refused`, `garbage_is_refused`.
- [ ] **Step 2: Run** `cargo test --lib security`; fails.
- [ ] **Step 3: Implement.** `hash`/`verify` run in `tokio::task::spawn_blocking`. JWT: HS256 only (`Validation::new(Algorithm::HS256)`), `iss = "jarida"`, `aud = "jarida-admin"`, zero leeway; `verify` takes `now` and checks `exp` against it rather than the system clock.
- [ ] **Step 4: Run** `make test.unit`; passes.
- [ ] **Step 5: Commit** `feat(security): add argon2id password hashing and HS256 access tokens`.

---

### Task 9: Invite email

**Files:**
- Modify: `src/lib/outbound/email/{mod.rs, email_sender.rs, log_email_sender.rs, resend_email_sender.rs}`

**Interfaces:**
- Consumes: `InviteSenderPort` (Task 5).
- Produces: `EmailSender`, `LogEmailSender` and `ResendEmailSender` implement `InviteSenderPort`. Constructors gain `invite_url: String`: `LogEmailSender::new(base_url, invite_url)`, `ResendEmailSender::new(http_client, sender, app_base_url, invite_url)`. `fn invite_link(invite_url: &str, token: &InviteToken) -> String` in `email/mod.rs`.

- [ ] **Step 1: Write failing tests:** `the_invite_link_appends_the_token` (`https://admin.example.com/invite` → `…/invite?token=<t>`; `…/invite?x=1` → `…/invite?x=1&token=<t>`); a Resend test in the existing wiremock style asserting the request goes to `/emails`, to the invitee, with subject `You have been invited to administer Jarida` and a body containing the link; `the_log_sender_logs_no_token_in_debug`.
- [ ] **Step 2: Run** `cargo test --lib email`; fails.
- [ ] **Step 3: Implement.** Resend sends with an `Idempotency-Key` derived from the invite token digest, like the confirmation email does from its token.
- [ ] **Step 4: Run** `make test.unit`; passes.
- [ ] **Step 5: Commit** `feat(email): send admin invites`.

---

### Task 10: Auth and password-hashing settings

**Files:**
- Create: `src/lib/app/config/{auth_settings.rs, password_hashing_settings.rs}`; modify `settings.rs`, `app/config/mod.rs`
- Modify: `configuration/{base.yaml, local.yaml, docker.yaml, production.yaml}`

**Interfaces:**
- Produces: `AuthSettings { secret_key: SecretString, expiration_in_minutes: u32, refresh_expiration_in_days: u32, invite_expiry_hours: u32, invite_url: String, login_failures_per_period: u32, login_failure_period_minutes: u32 }` with `fn validated_secret(&self) -> anyhow::Result<SecretString>` (error `auth.secret_key must be at least 32 bytes` when shorter); `PasswordHashingSettings { memory_cost: u32, time_cost: u32, parallelism: u32 }`. `Settings` gains `auth` and `password_hashing`.

- [ ] **Step 1: Write failing tests** in `auth_settings.rs`: `a_short_secret_is_refused`, `a_32_byte_secret_is_accepted`.
- [ ] **Step 2: Run**; fails.
- [ ] **Step 3: Implement**, then YAML: `base.yaml` `auth` keeps `expiration_in_minutes: 15`, `refresh_expiration_in_days: 7`, adds `invite_expiry_hours: 72`, `invite_url: "http://127.0.0.1:8900/docs/invite"`, `login_failures_per_period: 5`, `login_failure_period_minutes: 15`; removes `secret_key` and `refresh_key`. `local.yaml` and `docker.yaml` get a development `auth.secret_key` of at least 32 bytes. `production.yaml` loses its committed `secret_key` and `refresh_key`; a comment says to set `APP_AUTH__SECRET_KEY`. Test configuration: `get_configuration()` with `APP_ENVIRONMENT=local` must still load.
- [ ] **Step 4: Run** `make test.unit` and `make test.integration`; pass.
- [ ] **Step 5: Commit** `feat(config): add auth and password hashing settings without default secrets`.

---

### Task 11: HTTP errors, bearer tokens and the auth endpoints

**Files:**
- Modify: `src/lib/inbound/http/responses/api_error.rs`, `src/lib/inbound/http/api.rs`, `src/lib/inbound/http/mod.rs`, the existing subscriptions handler tests (new `ApiV1::scope` arity)
- Create: `src/lib/inbound/http/test_support.rs` (`#[cfg(test)]`), `src/lib/inbound/http/auth/**`

**Interfaces:**
- Consumes: `AuthenticationServicePort` and its DTOs (Task 5), `AdminServicePort` (Task 6).
- Produces:
  - `ApiError::Unauthorized(String)` → `401` with `WWW-Authenticate: Bearer`; `ApiError::Forbidden(String)` → `403`.
  - `ApiV1::scope<S: SubscriptionServicePort, A: AuthenticationServicePort + AdminServicePort>(subscription_service: web::Data<S>, access_service: web::Data<A>) -> Scope`, mounting `/auth` and `/admin` alongside `/subscriptions`.
  - `BearerToken(String)`: `FromRequest`; missing header, non-Bearer scheme or empty token → `ApiError::Unauthorized("missing or malformed bearer token")`. Scheme matched case-insensitively; surrounding whitespace trimmed.
  - `test_support::{UnusedSubscriptionService, UnusedAccessService}` — stubs whose every method is `unimplemented!()`, for tests of the other resource.
  - Routes (all JSON): `POST /api/v1/auth/login` `{email, password}` → `200` `{access_token, token_type: "Bearer", expires_in, refresh_token}`; `POST /api/v1/auth/refresh` `{refresh_token}` → same shape; `POST /api/v1/auth/logout` `{refresh_token}` → `204`; `POST /api/v1/auth/invites/accept` `{token, password}` → `204`.
  - `fn refresh_token_from(body: &RefreshRequestDto) -> Result<RefreshToken, ApiError>` in `auth/handlers/refresh/handler.rs` — the one place the token source is read (the spec's "Browser later").
  - Error mapping: `InvalidCredentials`, `InvalidRefreshToken`, `Unauthenticated` → `401`; `TooManyAttempts` → `429` with `Retry-After` (same rounding as subscribe); `InvalidInvite` → `400` `invalid or expired invite`. Login DTO parse failures (bad email, password outside 12–128) → `401` `invalid email or password`. Accept-invite password policy failures → `400` with the `PasswordError` message.

- [ ] **Step 1: Write failing tests** next to each handler, stub service in `actix_web::test`:
  - bearer *(Review Focus)*: `no_header_is_401`, `basic_scheme_is_401`, `bearer_without_token_is_401`, `lowercase_bearer_is_accepted`, `extra_spaces_are_trimmed` — via a test-only route that echoes the token.
  - `unauthorized_responses_carry_www_authenticate`.
  - login: `valid_credentials_return_tokens` (body has `"token_type":"Bearer"` and `"expires_in":900`), `invalid_credentials_are_401_with_the_generic_message`, `a_malformed_email_is_the_same_401`, `a_short_password_is_the_same_401`, `too_many_attempts_is_429_with_retry_after`.
  - refresh: `a_valid_token_returns_new_tokens`, `an_invalid_token_is_401`, `a_malformed_token_is_401`.
  - logout: `logout_is_204`.
  - accept: `accepting_is_204`, `an_invalid_invite_is_400`, `a_weak_password_is_400_with_the_reason`.
- [ ] **Step 2: Run** `cargo test --lib inbound`; fails.
- [ ] **Step 3: Implement**; update the subscriptions handler tests to pass `web::Data::new(UnusedAccessService)` as the second scope argument.
- [ ] **Step 4: Run** `make test.unit`; passes.
- [ ] **Step 5: Commit** `feat(auth): add login, refresh, logout and invite acceptance endpoints`.

---

### Task 12: Admin endpoints

**Files:**
- Create: `src/lib/inbound/http/admin/**`; modify `api.rs`

**Interfaces:**
- Consumes: `BearerToken`, `ApiError::{Unauthorized, Forbidden}`, `ApiV1::scope` (Task 11); `AdminServicePort` (Task 6).
- Produces routes. Each handler takes `BearerToken`, calls `authenticate`, then the admin operation:
  - `GET /api/v1/admin/me` → `200` account DTO `{id, email, role, status}`
  - `GET /api/v1/admin/accounts` → `200` list of account DTOs
  - `POST /api/v1/admin/accounts` `{email}` → `201` account DTO
  - `POST /api/v1/admin/accounts/{id}/invite` → `204`
  - `DELETE /api/v1/admin/accounts/{id}/invite` → `204`
  - `DELETE /api/v1/admin/accounts/{id}` → `204`
  - Mapping: `Forbidden` → `403`; `NotFound` → `404`; `AlreadyActive`, `LastOwner` → `409`; `Unauthenticated` → `401`; a malformed `{id}` → `404`.

- [ ] **Step 1: Write failing tests:** `me_returns_the_caller`, `me_without_a_token_is_401`, `an_admin_listing_accounts_is_403`, `inviting_returns_201_with_an_invited_account`, `inviting_an_active_email_is_409`, `resending_for_an_unknown_account_is_404`, `removing_the_last_owner_is_409`, `a_malformed_account_id_is_404`.
- [ ] **Step 2: Run**; fails.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `make test.unit`; passes.
- [ ] **Step 5: Commit** `feat(admin): add account management endpoints`.

---

### Task 13: Composition root, CLI and end-to-end tests

**Files:**
- Modify: `src/lib/app/application.rs`, `src/lib/app/mod.rs`, `src/bin/server/main.rs`, `Cargo.toml`, `tests/conf/test_app.rs`
- Create: `src/lib/app/cli.rs`, `tests/inbound/http/admin_auth.rs`
- Modify: `docs/api/README.md` (list the new endpoints and the CLI)

**Interfaces:**
- Consumes: everything above.
- Produces:
  - `pub fn access_service(configuration: &Settings, postgres: PostgresClient) -> anyhow::Result<AccessService<AccessDatastore, Argon2PasswordHasher, JwtAccessTokens, EmailSender>>` in `application.rs`, used by both the server and the CLI. `run()` passes it as the second `ApiV1::scope` argument.
  - `app::cli`: `pub async fn create_owner(configuration: Settings, email: &str, password: &str, os_user: &str) -> anyhow::Result<()>`, `pub async fn reset_password(configuration: Settings, email: &str, password: &str, os_user: &str) -> anyhow::Result<()>`.
  - `jarida_server` with no subcommand serves (the Docker `ENTRYPOINT` is unchanged); `jarida_server admin create-owner --email <e> [--password-stdin]` and `jarida_server admin reset-password --email <e> [--password-stdin]` (clap). The password comes from `rpassword::prompt_password` (asked twice, must match) or one line of stdin; the OS user from `$USER`, else `unknown`.

- [ ] **Step 1: Capture email in the harness.** Invite tokens are stored hashed, so tests cannot read them from the database the way the confirm tests read Confirmation Tokens. In `tests/conf/test_app.rs`, `spawn_app()` starts a `wiremock::MockServer`, mounts `POST /emails` → `200` `{"id": "test"}`, and sets `email.provider = resend`, `email.resend.base_url` = the mock's URI, `email.resend.api_key = "test"`. `TestApp` gains `pub async fn invite_tokens(&self) -> Vec<String>`, which parses `token=<64 hex>` out of each captured `/emails` request body whose subject is the invite subject. Existing subscription tests keep passing because every send gets a `200`.
- [ ] **Step 2: Write failing end-to-end tests** in `admin_auth.rs` with `spawn_app()`:
  - `the_owner_invites_an_admin_who_logs_in_but_cannot_manage_admins`: `cli::create_owner` → owner logs in → `POST /admin/accounts` → accept with `invite_tokens()[0]` → admin logs in → `GET /admin/me` is `200` with `"role":"admin"` → `GET /admin/accounts` is `403`.
  - `a_removed_admin_is_locked_out_at_once`: as above, then the owner removes the admin → the admin's existing access token gets `401` on `/admin/me`, and their refresh token gets `401`.
  - `nothing_the_api_does_is_reported_as_out_of_band`: after the two flows, `unmatched_changes.sql` on `pool()` returns no rows.
  - `a_change_made_with_sql_is_reported`: as owner on `pool()`, `UPDATE accounts SET role = 'owner'` for the admin; the query returns that change with `db_user = 'postgres'`.
  - `reset_password_ends_existing_sessions`: log in, `cli::reset_password`, the old refresh token gets `401`, the new password logs in.
- [ ] **Step 3: Run** `cargo test --test integration admin_auth`; fails.
- [ ] **Step 4: Implement** the composition root, `cli.rs` and the subcommands.
- [ ] **Step 5: Run** `make ci.check`; passes. Manually: `cargo run -- admin create-owner --email you@example.com` against the compose database, then `curl` login.
- [ ] **Step 6: Docs.** `docs/api/README.md`: the endpoints from Tasks 11–12, the CLI subcommands, and `make db.audit.unmatched`.
- [ ] **Step 7: Commit** `feat(app): wire access into the server and add owner CLI commands`.

---

## Decisions this plan makes beyond the spec

- A `sessions` table, so "is this Session live?" is one row lookup; `refresh_tokens.session_id` references it.
- Opaque tokens are two v4 UUIDs (244 random bits), matching how `ConfirmationToken` gets randomness and keeping `rand` out of `domain/`. Hashing them is a storage concern, done in the datastore adapter.
- `PasswordHasherPort::verify(_, None)` carries the dummy-hash rule, so the timing guarantee is part of the port contract.
- Invite, login-limit and URL settings live under `auth`, not a new `admin` section.
- Every handler calls `authenticate` itself through a `BearerToken` extractor instead of middleware, which keeps handlers generic over the service ports the way `ApiV1::scope` requires.
- Login DTO parse failures return the generic `401`, so a malformed email or short password reveals nothing more than a wrong password.
- No CI config changes: both pipelines run the database through testcontainers, which Task 1 changes.
