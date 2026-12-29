# Transactional outbox for every email: design

Status: built (PRs #53-#56); approved 2026-12-02 (revised after review: email service contract, superseded review emails). Roadmap: the first slice of "Posts and delivery" (SanctumLabs/jarida#13). It implements SanctumLabs/jarida#11 phase 1, widened by the user to every email the application sends. It supersedes the 2026-11-10 outbox design on branch `claude/wizardly-babbage-qnax4h`, which predates Admin authentication, Newsletters, Unsubscribe and Publisher Accounts. This document keeps that design's core (claim, lease, fencing, retries, priority, relay lifecycle) and changes what the code it was written against no longer matches.

Related issues:
- SanctumLabs/jarida#10: the epic.
- SanctumLabs/jarida#12: re-drive and visibility. Out of scope here.
- Retention is in scope (*user decision*, 2026-12-03): payloads hold addresses, so finished rows are deleted once `outbox.settled_retention_days` (Delivered, Discarded) or `outbox.dead_retention_days` (Dead) passes. A background task on every instance deletes them hourly, at most 1,000 rows per statement. A Dead row can be re-driven only while it is kept.
- SanctumLabs/jarida#13: Newsletter Issues through the outbox. Next.
- The comment on SanctumLabs/jarida#11 asking for a restore-window reminder email. Out of scope here; this design leaves room for it.

## Intent

Jarida sends email in three ways today, and all three can lose or delay mail:

- **Confirmation Requests** are sent through Resend inside `POST /subscriptions` (`SubscriptionService`, `src/lib/domain/newsletter/service.rs`, through `EmailSenderPort`). A slow Resend makes Subscribe slow. A Resend outage makes Subscribe answer 500, even though the Subscription and its token were already committed. Each retry spends one of the Subscriber's Confirmation Request Limit slots.
- **Admin Invites** are sent inside the invite request (`AccessService`, through `InviteSenderPort`), with the same failure.
- **The six Publisher emails** (verification, already registered, verified, rejected, suspended, reinstated) are handed to a detached `tokio::spawn` (`PublisherNotifierPort`, `ResendEmailSender::dispatch`). They never fail the request. But a send still in flight when the server stops is lost without a trace, and a send dropped by the `email.max_pending_sends` cap is lost too. The PR SanctumLabs/jarida#40 reviewers flagged this.

The fix is a transactional outbox. A domain write that owes an email records it in `outbox_messages` **in the same database transaction**. A relay, running inside every app instance, claims due rows, delivers them, and records the outcome. The request path never talks to the email provider.

## Goals

- Every email the application sends today goes through the outbox: Confirmation Requests, Admin Invites and the six Publisher emails.
- The change that makes an email owed and the outbox row commit together. If the transaction commits, the email will be attempted. If it rolls back, nothing is sent.
- No request fails, or waits, because the email provider is slow or down.
- Delivery is at-least-once. Every attempt of one message carries the same `Idempotency-Key` (the message id), so the provider drops a duplicate within its 24-hour key retention.
- Transient failures are retried with exponential backoff. Permanent rejections and exhausted retries end `dead`, logged at `error`.
- Delivery-time rules hold. For example, no Confirmation Request for a Subscription that was Confirmed meanwhile, and no verification link that a resend has replaced.
- Several app instances can run the relay at once without sending a message twice in normal operation.
- **Invite Tokens and Verification Tokens are never stored** (user decision, option C). The outbox derives them from the message id with a server key, so only their digest is ever written, as today.
- The outbox mechanics live once, in their own domain context. Each context plugs in its own message kinds and delivery rules (user decision, option 1).

## Non-goals

- A message broker (Kafka, SQS, RabbitMQ). The outbox is the queue.
- Internal, in-process events in the outbox. Every row is one email to one person outside the application.
- LISTEN/NOTIFY wake-ups. Polling at 1 s is enough.
- Metrics, alerting and re-driving `dead` rows (SanctumLabs/jarida#12).
- Newsletter Issues, Posts and scheduling (SanctumLabs/jarida#13).
- The restore-window reminder. It becomes one more kind later. `available_at` already lets a message be due in the future.
- Changing how Confirmation Tokens are stored. They are already stored in plain text in `subscription_tokens`, and the payload carries them as before.

## Anti-goals (a failure even if it technically works)

- A relay that holds a transaction or a row lock across an HTTP call. Lease, don't lock.
- A redelivery under a fresh idempotency key. That is a duplicate email.
- A relay that dies silently while the HTTP server keeps answering 2xx.
- An Invite Token or Verification Token at rest, in the outbox, a log line, a Change Record or a backup.
- Serde, sqlx, JSON or crypto types in `src/lib/domain`.
- A free-form `kind` string that any caller can invent.
- Losing the timing safety of sign-up and resend (rulings R10 and R20 of the Publisher Accounts work): their handlers still answer at once, whatever the outcome.

## Approaches (decided)

1. **One shared outbox context that the other contexts plug into (chosen).** `domain/outbox` owns the table's port, claim, lease, fencing, retry schedule and the relay's service. The `newsletter` and `access` contexts each define their kinds and a delivery handler for them. Each context's datastore inserts the outbox row inside its own transaction through one shared adapter helper. The relay dispatches each claimed row to the handler for its kind. The fiddly claim and lease code exists once, and future kinds (Issues, reminders) plug in.
2. **One table, a relay per context.** Rejected: it duplicates the claim and lease code, which will drift, and two relays would compete for the provider's rate limit once Issues arrive.
3. **A job-queue crate (apalis, sqlxmq).** Rejected, as in the 2026-11-10 design: it brings its own schema and job model, and enqueueing inside our own `sqlx::Transaction` would need checking crate by crate.

Token handling (decided, option C): tokens are derived, never stored. Option A (store the raw token until the email is sent, then wipe it) left admin-granting tokens in backups. Option B (encrypt the token in the row) needed the same production secret as C but still stored the token.

## Architecture

```
 request path                                         relay (tokio task, every instance)
     │                                                        │ every poll_interval
     ▼                                                        ▼
 <context> service                                  OutboxService::deliver_due
   builds the domain change + OutboxMessage           1. claim_due(batch, lease, known kinds)
     │                                                 2. per message: handler for its kind
     ▼                                                    loads current state, applies rules,
 <context> datastore (one transaction)                    builds and sends the email
   domain rows + outbox_messages row                   3. complete(claim, outcome), fenced
   (+ token digest derived from the message id)                │
                                                              ▼
                                                          Resend
```

### Where the pieces live

| Piece | Module | Why there |
|---|---|---|
| `OutboxMessageId`, `ClaimId`, `OutboxKind`, `OutboxMessage`, `ClaimedMessage`, `DeliveryOutcome`, `RetrySchedule` | `domain/outbox/` | Mechanics shared by every context. |
| `OutboxDatastorePort` (`claim_due`, `complete`) | `domain/outbox/ports/` | Claim and complete. |
| `DeliveryHandlerPort` (or a closed `enum` of handlers, builder's call): given a claimed message of a kind it owns, return a `DeliveryOutcome` | `domain/outbox/ports/` | The plug-in point. |
| `OutboxService::deliver_due` | `domain/outbox/service.rs` | Claim, dispatch by kind, record outcomes, retry schedule. |
| Newsletter kinds and their handler (Confirmation Request) | `domain/newsletter/` | The rules belong to the Subscription. |
| Access kinds and their handler (Invite, the six Publisher emails) | `domain/access/` | The rules belong to the Account, Invite and Publisher Profile. |
| `MessageTokensPort`: derive a token from a message id | `domain/outbox/ports/` (used by `access`) | Option C. Crypto lives in the adapter. |
| HMAC adapter for `MessageTokensPort` | `outbound/tokens/` | Next to `HmacUnsubscribeTokens`, which uses the same pattern. |
| `OutboxDatastore`, `insert_outbox_message(tx, ..)` | `outbound/datastore/outbox_datastore.rs` | Claim SQL, lease, fencing, JSON payload encoding. |
| Relay loop | `inbound/worker/outbox_relay.rs` | A timer is a driving actor, like an HTTP request. |
| `OutboxSettings`, relay spawn and shutdown | `app/config/outbox_settings.rs`, `app/application.rs` | Composition root. |

Domain contexts never depend on each other: `domain/outbox` knows nothing of Subscriptions or Accounts, and each context's handler depends only on its own context plus `domain/outbox`.

## Message kinds and payloads

The payload is a **reference plus the minimum**: the relay loads current state at send time. That keeps personal data out of a second table and makes the delivery-time rules possible. The email address, the Subscriber Name and the Newsletter Name are always loaded at send time, never copied into the row.

| Kind | Context | Priority | Payload |
|---|---|---|---|
| `confirmation_request` | newsletter | 0 | `subscription_id`, `token` (the Confirmation Token, as stored today) |
| `admin_invite` | access | 0 | `invite_id` |
| `publisher_verification` | access | 0 | `account_id`, `verification_token_id` |
| `publisher_already_registered` | access | 0 | `account_id` |
| `publisher_verified` | access | 0 | `account_id` |
| `publisher_rejected` | access | 0 | `account_id`, `reason` |
| `publisher_suspended` | access | 0 | `account_id`, `reason` |
| `publisher_reinstated` | access | 0 | `account_id` |

- `reason` is a Review Reason, already kept in the Audit Event detail. It is not secret, and copying it means the email says exactly what the Admin wrote at the time.
- Priority 0 is transactional. 10 is reserved for bulk Issues (SanctumLabs/jarida#13), so a transactional email recorded during a large send overtakes the remaining Issue rows.

## Derived tokens (option C)

- An Invite Token or Verification Token is `HMAC-SHA256(outbox.token_key, outbox_message_id)`, written as the 64 lowercase hex characters that `InviteToken::new` and `VerificationToken::new` already accept.
- **When the email is owed**, the access service creates the `OutboxMessage` first. The token is derived from its id, and only the token's SHA-256 digest is stored in `invites` or `verification_tokens`, in the same transaction as the outbox row. This is the same digest these tables already hold, so `accept_invite` and `verify_email` don't change.
- **When it is sent**, the handler derives the same token again from the message id and builds the link. Every retry rebuilds the identical token, so a retry of an attempt that actually succeeded sends the same link under the same idempotency key.
- **Check before sending**: the handler compares the derived token's digest with the stored one. A mismatch means the key changed while the message waited. The row then ends `dead` ("token key changed"), and the person can ask for a new link. Rotating the key therefore invalidates only links that were still waiting to be sent, not links already delivered.
- **The key**: `outbox.token_key`, a secret of at least 32 bytes, validated like `subscriptions.unsubscribe_secret_key` (`validate_secret`). It has no default in production (`APP_OUTBOX__TOKEN_KEY`). local, docker and test configurations carry development values.
- **Never in logs**: the token types already redact themselves in `Debug`. The handler builds the link and passes it to the sender; neither logs it.

## Data model

```sql
CREATE TABLE outbox_messages(
    id uuid PRIMARY KEY,                         -- also the Idempotency-Key, and the token derivation input
    seq bigint GENERATED ALWAYS AS IDENTITY,     -- recording order; decides which review email is newer
    kind text NOT NULL,
    payload jsonb NOT NULL,                      -- kind-specific, encoded by the adapter
    payload_version smallint NOT NULL,
    subject_id uuid NOT NULL,                    -- the Subscription, Invite or Account it is about; for ops queries
    priority smallint NOT NULL,                  -- lower is sooner: 0 transactional, 10 bulk
    status text NOT NULL DEFAULT 'pending',
    attempts integer NOT NULL DEFAULT 0,         -- incremented at claim, so a crash mid-send still counts
    available_at timestamptz NOT NULL DEFAULT now(),
    claim_id uuid NULL,                          -- fencing token of the current claim
    locked_until timestamptz NULL,               -- lease expiry of the current claim
    last_error text NULL,                        -- the latest failed attempt; never a response body, an address or a token
    outcome_reason text NULL,                    -- why the row ended discarded or dead; set once, with the status
    created_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz NULL,
    CONSTRAINT outbox_messages_kind_check CHECK (kind IN (
        'confirmation_request', 'admin_invite', 'publisher_verification',
        'publisher_already_registered', 'publisher_verified', 'publisher_rejected',
        'publisher_suspended', 'publisher_reinstated')),
    CONSTRAINT outbox_messages_status_check CHECK (status IN ('pending', 'delivered', 'discarded', 'dead'))
);
CREATE INDEX outbox_messages_due_idx ON outbox_messages(priority, available_at) WHERE status = 'pending';
CREATE INDEX outbox_messages_subject_id_idx ON outbox_messages(subject_id, kind, seq);
GRANT SELECT, INSERT, UPDATE ON outbox_messages TO jarida_app;
```

- **Constrained twice:** `kind` is a `CHECK` in the schema and an enum in Rust. Adding a kind is a migration that widens the `CHECK`, a payload variant, and its delivery rule. `CONTEXT.md` and the payload's doc comment state that every row leaves the application.
- **Not audited:** `outbox_messages` gets no `record_change()` trigger. It is delivery plumbing, its rows reference audited rows, and each owed email already follows an Audit Event of the change that caused it. The builder adds it to AGENTS.md as a deliberately unaudited table (my call).
- **Versioning:** `payload_version` lets a newer binary read rows an older one wrote during a rolling deploy. A row the adapter cannot decode ends `dead` with the decode error.

| Status | Meaning | Terminal |
|---|---|---|
| `pending` | Waiting, or claimed and in flight (`locked_until` in the future) | no |
| `delivered` | The provider accepted it | yes |
| `discarded` | A delivery-time rule said not to send it | yes |
| `dead` | Rejected, retries exhausted, undecodable, or its token key changed | yes |

## Relay

Unchanged from the 2026-11-10 design.

- **Claim:** a single `UPDATE outbox_messages SET claim_id = $1, locked_until = now() + $2, attempts = attempts + 1 WHERE id IN (SELECT id ... WHERE status = 'pending' AND available_at <= now() AND (locked_until IS NULL OR locked_until <= now()) AND kind = ANY($3) ORDER BY priority, available_at LIMIT $4 FOR UPDATE SKIP LOCKED) RETURNING ...`.
  - No transaction stays open while sending.
  - `SKIP LOCKED` gives concurrent relays disjoint batches.
  - `kind = ANY(known kinds)` means an older binary never claims a kind it cannot handle.
  - All time comparisons use the database clock.
- **Complete, fenced:** every completion is `UPDATE ... WHERE id = $id AND claim_id = $claim`.
  - Zero rows means the lease expired and another relay took the row. The stale relay gets `ClaimLost`, logs it at `warn`, and skips.
  - `Delivered`, `Discarded{reason}` and `Dead{reason}` set the status, `outcome_reason` and `completed_at`, and clear the lease. Every discard and every dead row carries a reason; there is no terminal row without one except `delivered`.
  - `RetryIn{delay, error}` sets `available_at = now() + delay` and `last_error`, and clears the lease.
- **Typed send failures:** the sender returns `SendError::{Retryable, Rejected}`, mapped from the email service's answer as the contract below defines.
  - The sender takes the `OutboxMessageId` as the `Idempotency-Key`. That replaces today's fresh `Uuid::new_v4()` per send.
- **Retry schedule:**
  - Delay after attempt *n* is `min(base × 2^(n-1), cap)` ±20 % jitter, with base 10 s, cap 1 h and 10 attempts. That spans about 1.5 h.
  - `RetrySchedule::new` rejects any schedule whose worst case reaches the email service's key retention (`outbox.provider_key_retention_hours`, 24 for Resend).
  - `HttpClient`'s in-attempt retries stay. They absorb blips; the outbox absorbs outages.
- **Loop:**
  - Claim up to `batch_size` messages and send them one at a time. A full batch starts the next tick at once.
  - Startup fails unless `lease ≥ 2 × batch_size × send_timeout`. `send_timeout` is the Resend client's total deadline, which `application.rs` already sets.
  - A failed tick (database unreachable) is logged at `error`, and the loop carries on.
- **Lifecycle:**
  - `Application::run` runs the HTTP server and the relay together.
  - On shutdown the relay finishes the message in hand and stops.
  - If the relay task ends by itself (a panic), `run` returns an error and the process exits, so the orchestrator restarts it.
  - `outbox.relay_enabled` (default `true`) lets a deployment run the relay on some instances only.

## The email service contract

Jarida is moving from calling Resend directly to an email service the user owns, which will take over delivery and idempotency. That service keeps a consistent API, so the switch is a change of adapter configuration, not of this design. Jarida's side stops at "the service accepted this message under this key". How and when the email reaches an inbox is the service's concern.

The outbox depends on these guarantees from whatever sits behind the sender port. The owned service must provide them, and they are what its API is held to:

| Guarantee | Why the outbox needs it |
|---|---|
| A request carrying an `Idempotency-Key` the service has already **accepted** returns that original acceptance (2xx), whatever the new body. The key alone identifies the message. | Each attempt loads the address and names fresh, so a retry's body can differ from the first. A repeat must never be a second email, and must never look like a failure. |
| A request whose key is **still being processed** answers a retryable status (409 or 429). | A lease can expire mid-send, and another relay then sends again under the same key. |
| A key from a request the service **rejected** is not retained, so a corrected retry can succeed. | A rejection ends the row `dead`; a re-drive (SanctumLabs/jarida#12) reuses the id. |
| Keys are retained for at least `provider_key_retention_hours`. | The retry schedule is checked against it at startup. |
| 2xx is accepted; 408, 429, 5xx, and 401 and 403 are retryable; any other 4xx is a rejection. 401 and 403 mean our key or sending domain is wrong, which an operator can fix within the retry schedule (about 1.5 h) (*user decision*, 2026-12-04). | The relay's outcome mapping. |

**While Resend is still the adapter** (Jarida maps its answers onto the contract; my call):
- `409 concurrent_idempotent_requests` is `Retryable`.
- `409 invalid_idempotent_request` (same key, different body) is `Rejected`, so the row ends `dead` with reason "idempotency conflict" and is logged at `error`. The earlier draft counted it as `Delivered`. That assumed Resend only keeps keys it accepted, which nobody verified, and a wrong guess would mark an unsent email delivered without a trace. A loud `dead` is the safer default until the owned service provides the first guarantee.
- An oversized `2xx` body is still a success.
- This closes the HttpClient design's "known concern" about 409 (`docs/superpowers/specs/2026-11-08-http-client-design.md`).

## Delivery rules

The handler loads current state and decides. "Dead" below means the row ends `dead` with that reason.

| Kind | Discarded when, at send time | Dead when |
|---|---|---|
| `confirmation_request` | the Subscription is no longer Pending (Confirmed, Expired, or Ended: Unsubscribed, Removed or Closed), or its Newsletter is Deleted (*user decision*). An Unpublished Newsletter still gets the email: Confirm works while it is Unpublished, and Issues resume on republish | the Subscription doesn't exist |
| `admin_invite` | the Invite is revoked, accepted or expired, or a resend replaced it | the Invite doesn't exist; the derived token's digest doesn't match |
| `publisher_verification` | the token is used, replaced or expired, or the Account is no longer Unverified | the token row doesn't exist; the digest doesn't match |
| `publisher_already_registered` | the Account is Removed. Its role is not checked: a Publisher, an Admin or the Owner gets it, as before the outbox (*ruling R9, open to the user's reversal*) | the Account doesn't exist |
| `publisher_verified`, `_rejected`, `_suspended`, `_reinstated` (the review emails) | the Account is Removed, or no longer has the Publisher role, for example after an Admin invite took an Abandoned Sign-up over (*user decision*); or a newer review email for the same Account has been recorded (*user decision*, see below) | the Account doesn't exist |

Nothing in the codebase deletes Subscriptions, Invites, Accounts or token rows today, so the "doesn't exist" cases are defensive.

All kinds also follow the provider rules: a retryable failure backs off unless attempts are exhausted, in which case the row is dead. A rejection is dead.

- **Queued Confirmation Requests (my call):** after an outage, every Confirmation Request still waiting is sent. Each comes from a real Subscribe and each token works. The Confirmation Request Limit caps them at 3 an hour. This was open question 3 of the 2026-11-10 design.
- **Dead messages (my call):** logged at `error` with the message id, kind and subject id, never an address. Alerting stays in SanctumLabs/jarida#12.
- **Superseded review emails (user decision):** a review email is abandoned when a newer one for the same Account exists, so a Publisher never receives a stale review decision after a current one.
  - "Newer" means another review-kind row with the same `subject_id` and a higher `seq`, in any status. Review actions on one Account already lock its Publisher Profile row `FOR UPDATE` and check its version (`access_datastore.rs`). The review email's outbox row must be inserted after that lock is taken, so `seq` order is decision order.
  - The check runs at send time, so it also covers an older email that failed, waited for a retry, and is now due after the newer one was delivered.
  - The row ends `discarded` with `outcome_reason` "superseded by <kind> <message id>", and the relay logs that at `info` with the message id, kind and subject id. An operator can read why from the row alone.
  - An email already accepted by the email service cannot be recalled. If "verified" was sent before "suspended" was recorded, the Publisher gets both, in the right order.
  - Consequence to accept (my call): after a quick suspend and reinstate, only "reinstated" is sent. Its copy must stand on its own and not assume the Publisher saw the suspension email.

## What changes in the existing code

- **`EmailSenderPort`, `InviteSenderPort` and `PublisherNotifierPort` stop being called from request paths.** Their services build `OutboxMessage`s instead, and the datastores insert them in the same transaction as the change that made them owed. The ports' send methods move behind the delivery handlers, returning `SendError`, and taking the message id and the already-built link.
- **The access datastore methods** that issue tokens take the derived token's digest. These are `save_invite` (which also serves resend), `take_over_abandoned_sign_up`, `insert_publisher` and `replace_verification_token`.
  - A brand-new address that signs up while over the Verification Request Limit owes no email. It keeps today's behaviour: a digest is stored and never mailed. The token can be derived from a message id that never becomes a row, or drawn at random as today; either way it is never sent. The other Publisher emails' outbox rows ride in the transaction of their change: verify, reject, suspend, reinstate, and the already-registered branch of sign-up.
- **Sign-up and resend:** the handlers keep running the service call detached and answering 202 at once (ruling R20), and the per-IP limit and the `max_pending_sign_ups` cap stay. The "already registered" branch now writes an outbox row, so every sign-up branch writes something. That narrows the timing gap further.
- **Remove** the `email.max_pending_sends` semaphore and `ResendEmailSender::dispatch`'s detached spawn. The relay bounds concurrency now. Remove the `PublisherNotifierPort` "hand off without awaiting" contract (ruling R10), because the request path no longer touches the sender.
- **Behaviour changes to accept:**
  - Subscribe and Admin invite answer success once the email is recorded, even when Resend is down.
  - A Confirmation Request or Invite that Resend rejects no longer reaches the caller as an error. It is logged and its row ends `dead`.
  - Emails go out about one poll interval (1 s) later than today.

## Configuration

```yaml
outbox:
  relay_enabled: true
  poll_interval_milliseconds: 1000
  batch_size: 5
  lease_seconds: 120
  max_attempts: 10
  backoff_base_seconds: 10
  backoff_max_seconds: 3600
  provider_key_retention_hours: 24   # the email service's Idempotency-Key retention
  settled_retention_days: 7          # Delivered and Discarded rows are deleted after this
  dead_retention_days: 30            # Dead rows are kept longer, to look into or re-drive
  token_key: <no default in production; at least 32 bytes>   # APP_OUTBOX__TOKEN_KEY
```

## CONTEXT.md changes

Add these terms under a new "Delivery" heading:

- **Outbox Message:** an email the application owes someone, such as a Confirmation Request or an Invite. It is recorded in the same step as the change that made it owed, and delivered after. Every Outbox Message leaves the application. _Avoid_: event, job, task, notification.
- **Delivered / Discarded / Dead:** an Outbox Message's end. Delivered means the email provider accepted it. Discarded means that by the time it was due, the rules said not to send it. Dead means it could not be delivered and will not be tried again.

Then reword **Subscribe**, **Invite** and the Publisher email terms to say their email is an Outbox Message.

## Migration and rollout

- A new migration, `create_outbox_messages`, adds only the new table, so no existing rows change.
- **Invites and verification links issued before the deploy keep working.** Their digests are already stored, and their emails were already sent. Only new tokens are derived.
- **No in-flight messages to carry over.** Today's detached Publisher sends are either sent or lost by the time a deploy finishes.

## Testing

- **Domain:** each handler's rules have tests against in-memory adapters. So do the claim, complete and retry flow in `OutboxService`, and token derivation and the digest-mismatch case, with a fake `MessageTokensPort`.
- **Integration**, against real Postgres:
  - four concurrent claims of 20 due rows get 20 distinct rows;
  - a stale completion is `ClaimLost`;
  - unknown kinds stay unclaimed;
  - an undecodable payload ends `dead`;
  - each owed email's row commits with its change, and a refused change (Duplicate, the Confirmation Request Limit, the Invite and Publisher refusals) records no row;
  - no Invite or Verification Token appears in any table or Change Record.
- **End to end** with a wiremock email service (Resend's API today):
  - with Resend answering 503, Subscribe and invite are 2xx, and the row is `pending` with `attempts ≥ 1`;
  - with Resend healthy, every kind ends `delivered`, and the request's `Idempotency-Key` equals the row id;
  - `409 concurrent_idempotent_requests` leaves the row `pending` for a retry, and `409 invalid_idempotent_request` ends it `dead` with reason "idempotency conflict";
  - verify then suspend with the first send failing: "suspended" is delivered, "verified" ends `discarded` with a "superseded by" reason, every request for the "verified" email is answered 503 (HttpClient retries a 503 within one send, so its first attempt can make several requests), none of them gets a 2xx, and no request for it follows once it is superseded; "suspended" gets exactly one 2xx;
  - the existing Publisher end-to-end flow still passes with emails delivered by the relay;
  - Postgres unreachable during a tick stops neither the relay nor the HTTP server.

## Open, left to the builder

- Whether the plug-in point is a trait object registry or a closed enum dispatch in the composition root. Either keeps the contexts independent.
- How the work is split into stacked pull requests for review (user preference: stacked PRs, split left to the builder). Each PR must build, pass CI and keep email flowing on its own.
- Exact Rust names, the JSON field names within the payloads above, and file splits.
- The order of the work. Every step must keep email flowing: build the relay and handlers, then switch each context's request path over one at a time.
