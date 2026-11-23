# Unsubscribe and Removal: design

Status: draft for approval · Issue: SanctumLabs/jarida#15 · Follows: Newsletters (SanctumLabs/jarida#22)

## Intent

A Subscription can end in three ways:

- **Unsubscribe:** the Subscriber leaves a Newsletter.
- **Removal:** an Admin takes a Subscriber off a Newsletter.
- **Closing:** the Newsletter itself is gone for good.

Today none of these exist. A Subscription, once Confirmed, lasts forever.

The overriding concern is that **nobody is unsubscribed without meaning it**. The API must be sure the request comes from the person who subscribed. It must also never act just because an email scanner, link previewer or browser prefetch opened a link.

There is no frontend work in this project. The API serves a frontend page that a Subscriber reaches from a link in a Newsletter email.

## Goals

1. **Unsubscribe.** The Subscriber ends their own Subscription to one Newsletter by presenting a secret only they received.
2. **Unsubscribe Token.** Each Subscription has its own token. The email code can build the unsubscribe link for any Subscription at any time.
3. **Admin lookup.** An Admin finds a Subscriber's Subscription to a given Newsletter by email address.
4. **Removal.** An Admin ends that Subscription. The audit trail records who did it.
5. **Closing at purge.** When a Newsletter is purged (permanently deleted and its name or slug reclaimed), its remaining Subscriptions end in the same transaction.
6. **Subscribing again.** After any of these endings, the Subscriber can subscribe to the same Newsletter again through the normal flow, which means a fresh Pending Subscription and a fresh confirmation. The ended Subscription is never revived.

## Non-goals

| Deferred | Where it goes |
|---|---|
| Putting the unsubscribe link in emails, including a `List-Unsubscribe` header | SanctumLabs/jarida#13 (Newsletter Issue delivery). This project only provides the link. No email sent today carries it. |
| Starting an unsubscribe from the site without an email link, such as typing an email address or logging in | Later. Subscriber accounts are SanctumLabs/jarida#16. |
| Blocking or banning a Subscriber, permanently or for a period | A separate project. |
| Erasing a Subscriber's personal data | A separate project. Removal ends the Subscription and keeps the data. |
| A sweep that closes Subscriptions of Newsletters that are past their Restore Window but never purged | SanctumLabs/jarida#11 (outbox relay). Those Subscriptions stay dormant until then. They are harmless, because a Deleted Newsletter sends nothing. |
| A full list of a Newsletter's Subscribers for Admins | Not asked for. The lookup answers one email address at a time. |
| Any frontend | Not in this project. |

## Anti-goals

These would make the work a failure even if it technically ran:

- Opening a link (`GET`) ends a Subscription. Scanners and previewers would unsubscribe people.
- Anyone can end someone else's Subscription by knowing or guessing their email address, Subscription id or Newsletter id.
- An ended Subscription comes back to life, through Confirm, a resend, or Subscribing again.
- The public unsubscribe endpoint reveals anything stored about the Subscriber, such as their name, email or other Newsletters.
- An ending is missing from the audit trail, or appears twice.

## Decisions (agreed with the user)

- **Proof of identity is possession of the Unsubscribe Token.** It reaches the Subscriber only in email. For now the only way in is a link from an email.
- **Two steps.** The email link opens the frontend page. The page sends a separate, deliberate API request, and only that request unsubscribes.
- **Subscribing again** after Unsubscribe, Removal or Closing starts a fresh Subscription with a fresh confirmation.
- **Removal** is any Admin's call. Reasons include cleaning up test subscribers and enforcing standards. It ends the Subscription only, and keeps the data.
- **The Admin identifies the Subscriber** by email address and Newsletter.
- **Closing happens at purge**, in the same step. The sweep goes to SanctumLabs/jarida#11.
- **Unsubscribe links in emails wait for SanctumLabs/jarida#13.** No "you're subscribed" email is added before then.

## Design

### Subscription statuses

The stored status gains three ending values:

| Status | Meaning | Set by |
|---|---|---|
| `pending` | Existing. | |
| `confirmed` | Existing. | |
| `unsubscribed` | The Subscriber ended it. | Unsubscribe |
| `removed` | An Admin ended it. | Removal |
| `closed` | The Newsletter was purged. | Purge |

*My call:* the name `closed`. It needs a word that is not Unsubscribe or Removal, because the user's language ties each of those to who acted.

**Rules:**

- **Expired is still computed, not stored.** A Pending Subscription past its Confirmation Window is Expired. It can still be Unsubscribed (see below).
- **Ending statuses are final.** No operation moves a Subscription out of `unsubscribed`, `removed` or `closed`.
- **Every ending also records `ended_at`,** a new nullable `timestamptz` column. *My call.*
- **An ended Subscription is not Current.** A Subscriber with one can Subscribe again, which creates a new Pending Subscription. This already holds for Expired. The Duplicate check, Confirmed only, is unaffected.
- **Confirm refuses an ended Subscription** with a new `ConfirmError::Ended`, answered `410`. This closes the gap where an old Confirmation Token could revive one.
- **A resend** (Subscribing again while Pending) never touches an ended Subscription, because it isn't Current.
- **The status CHECK constraint is replaced** to allow the three new values. Existing indexes stay valid.

### Unsubscribe Token

- **One token per Subscription,** valid for the Subscription's whole life. Unsubscribing a Subscription that has already ended is a harmless no-op, so the token needs no expiry.
- ***My call:* it is derived, not stored.** The token is `<subscription id>.<MAC>`. The MAC is an HMAC-SHA256 over the Subscription id, keyed with a new secret, `subscriptions.unsubscribe_secret_key`. That secret is at least 32 bytes and follows the same rules as `auth.secret_key`: dev values live in local.yaml and docker.yaml, production sets it through `APP_SUBSCRIPTIONS__UNSUBSCRIBE_SECRET_KEY`, and startup fails if it is missing or short.
  - SanctumLabs/jarida#13 can build the link for any Subscription at send time, with no new table.
  - Nothing usable sits in the database.
  - Rotating the key invalidates every outstanding link at once. That is an accepted trade-off, so document it.
  - Verification uses a constant-time comparison.
- **It is a domain value** (`UnsubscribeToken`), parsed at the inbound edge. The domain gets a port, `UnsubscribeTokens`, to issue and verify tokens, so that the domain stays free of crypto crates. The HMAC implementation sits outside the domain.
- **The link.** A function, for example `NewsletterService`/`SubscriptionService::unsubscribe_link(&Subscription) -> Url`, builds `<subscriptions.unsubscribe_url>?token=<token>`. The new setting `subscriptions.unsubscribe_url` is validated the same way as `auth.invite_url`: absolute https in production, with no fragment. This is the "ability to embed" that SanctumLabs/jarida#13 will use. Only tests and SanctumLabs/jarida#13 call it.
- **It is distinct from the Confirmation Token.** A Confirmation Token never unsubscribes, and an Unsubscribe Token never confirms.

### Unsubscribe endpoint (public)

`POST /api/v1/subscriptions/unsubscribe` with body `{ "token": "<unsubscribe token>" }`.

- **No authentication.** The token is the proof.
- **`200 { "newsletter_id", "newsletter_name", "status": "unsubscribed" }`** when it ends a Pending (including Expired) or Confirmed Subscription. The name lets the frontend say "You've left *Weekly Rust*". Nothing about the Subscriber is returned.
- **`200` with the existing ending status** when the Subscription has already ended. That status is `unsubscribed`, `removed` or `closed`. It is idempotent and writes nothing.
- **`404`** for a malformed token, a bad MAC, or an unknown Subscription id. All three give the same body.
- **Unsubscribing is allowed whatever the Newsletter's status,** including Draft and Deleted but still restorable. A Subscriber who wants out of a deleted Newsletter must not come back on a restore. A purged Newsletter's Subscriptions are already `closed`.
- **There is no `GET` that acts.** *My call:* there is no `GET` preview endpoint either. The frontend page shows its own "Unsubscribe from this newsletter?" button and posts the token, so it learns the name only from the `POST` response. If a pre-confirmation preview turns out to be wanted, a read-only `GET` can be added later.
- **Rate limiting:** none new. A guessing attack has to forge a MAC.
- **Audit:** `subscription.unsubscribed`, `Actor::Subscriber(subscriber_id)`, resource `subscription:<id>`. It is recorded first, in the same transaction. The idempotent no-op records nothing.

### Admin lookup (by email)

`POST /api/v1/admin/newsletters/{id}/subscriptions/lookup` with body `{ "email": "…" }`.

- ***My call:* `POST` with a body, not `GET ?email=`.** This keeps email addresses out of URLs and access logs.
- **Auth:** an authenticated Admin, using `Role::can_manage_newsletters`. Authentication comes first, as on every admin route.
- **`200 { "subscription_id", "status", "subscribed_at", "ended_at" }`** for the Subscriber's **latest** Subscription to that Newsletter (*my call:* latest by `subscribed_at`, then id), whatever its status. Status values are `pending`, `expired`, `confirmed`, `unsubscribed`, `removed` or `closed`, with `expired` computed. The Admin can then see whether the Subscription has already ended.
- **`404`** if the email is unknown, or if the Subscriber has no Subscription to that Newsletter. Both give the same body. Unknown and purged Newsletters also give 404.
- **No name and no other Newsletters** in the response.
- **Read only,** with no audit event.

### Removal (admin)

`POST /api/v1/admin/newsletters/{id}/subscriptions/{subscription_id}/removal` with optional body `{ "reason": "…" }`.

- ***My call:* `POST …/removal` rather than `DELETE`.** The row is not deleted, and the optional reason needs a body.
- **The Subscription must belong to that Newsletter.** If it doesn't, the response is `404`, the same as for an unknown Subscription.
- **`200 { "subscription_id", "status": "removed", "ended_at" }`** when it ends a Pending or Confirmed Subscription.
- **`200` with the existing ending status** if the Subscription has already ended. It is idempotent and writes nothing.
- **Allowed whatever the Newsletter's status,** including Draft and Deleted. *My call:* a purged Newsletter answers `404`, as the lookup does; its Subscriptions are already `closed`.
- ***My call:* `reason`** is optional, at most 500 characters, and goes into the Audit Event's details only. It is never shown to the Subscriber.
- **Audit:** `subscription.removed`, `Actor::Account(admin)`, details `{ reason? }`. It is recorded first, in the same transaction.

### Closing at purge

- **The existing purge path** (`NewsletterDatastore::purge`, run when a name or slug is claimed) also sets `status = 'closed'` and `ended_at = now()` on that Newsletter's `pending` and `confirmed` Subscriptions, in the same transaction.
- **Audit:** the purge's existing `newsletter.purged` Audit Event covers the change. Its details gain `closed_subscriptions: <count>`. It does not write one event per Subscription. The resulting Change Records match that event's transaction. *My call:* this keeps a purge of a large Newsletter to one event.
- **Lock order** stays consistent with the subscription writes: the Newsletter row first, then subscriptions.

### Concurrency

Every ending runs in one transaction with this lock order, which is the existing order:

1. `audit::record`, which takes no row locks.
2. The Newsletter row `FOR SHARE`. Purge already holds it with `FOR NO KEY UPDATE`.
3. The Subscriber.
4. The Subscription `FOR UPDATE`.

At step 4 the status is re-read. If the Subscription has already ended, the transaction is dropped without a write, so the Audit Event rolls back. The `UPDATE` is also conditional on `status IN ('pending','confirmed')`, as a second guard.

The races that need tests:

- **Unsubscribe against Confirm:** whichever commits second sees the other's result. An Unsubscribe followed by a Confirm gives Confirm `410`.
- **Unsubscribe against Removal:** exactly one ending and one Audit Event.
- **Unsubscribe against purge:** exactly one ending, either `unsubscribed` or `closed`.
- **Two Unsubscribes:** one Audit Event.

### CONTEXT.md

Update the glossary in the same change:

- **New terms:** Unsubscribe Token, Unsubscribed, Removed (Subscription status; note it differs from the Account Status Removed), Closed, Ended (covering all three) and Admin Lookup.
- **Corrections:**
  - "A Confirmed Subscription ends by Unsubscribe or Removal" becomes "A Pending or Confirmed Subscription ends by Unsubscribe, Removal or Closing".
  - Confirm refuses an Ended Subscription.
  - Subscribing again after an Ending creates a new Subscription.

### Docs

`docs/api/README.md` gets:

- the three endpoints, with their status codes;
- the two-step rule (the API never acts on a link open);
- the new settings, including `APP_SUBSCRIPTIONS__UNSUBSCRIBE_SECRET_KEY`;
- the note that rotating that key invalidates every unsubscribe link.

## Constraints

Everything in AGENTS.md still applies:

- layering;
- value objects parsed at the edge;
- one error enum per operation;
- `ApiV1::scope` app-data typing;
- `query!` with `.sqlx/` committed;
- migrations that are append-only, with explicit grants and `jarida.actor` on audited-row changes;
- audit-first transactions;
- Conventional Commits;
- CONTEXT.md updated in the same change.

The `subscriptions` table is audited, so every write must sit in a transaction that records its Audit Event first.

## Tests that matter

- **Unsubscribe:** a forged MAC and an unknown id both answer 404. An already-ended Subscription is a no-op 200 with no event. An Expired Subscription can be unsubscribed. Unsubscribing a Deleted Newsletter's Subscription survives a restore and stays unsubscribed. Confirm after Unsubscribe answers 410. Subscribing again afterwards creates a new Pending Subscription.
- **Admin:** the lookup gives the same 404 for an unknown email and for no Subscription. Removal of a Subscription that belongs to another Newsletter answers 404. Removal works without a token. The reason is stored in the audit details only.
- **Purge:** it closes Pending and Confirmed Subscriptions and leaves already-ended ones alone, with one event and no unmatched Change Records.
- **Race tests:** as listed under Concurrency, using the existing `pg_stat_activity` lock-wait pattern.
- **Link builder:** a round trip from `unsubscribe_link` to verify. A token for Subscription A never verifies for B.

## Left to the builder

- Module and file layout within the conventions.
- Error type names.
- Whether `unsubscribe_link` sits on the subscription service or on a small dedicated port.
- The exact HMAC encoding, as long as it is URL-safe.
- Migration names.
- The exact wording of messages, which must be consistent with existing ones.

## Noticed in passing (not in scope)

- **Confirm is a `GET` today** (`GET /api/v1/subscriptions/confirm?token=`). Email scanners that open links therefore confirm Pending Subscriptions on the Subscriber's behalf. This weakens double opt-in, which is the same risk this design avoids for unsubscribe. It is worth a follow-up issue to make Confirm two-step as well.
- **Confirmation Tokens are stored in plain text** in `subscription_tokens`.
