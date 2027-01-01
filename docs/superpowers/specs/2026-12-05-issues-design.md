# Newsletter Issues and their delivery: design

Status: built (PRs #63, #64, #66-#68); approved by the user, 2026-12-05. Implements SanctumLabs/jarida#13 ("Outbox phase 2") on top of the transactional outbox (`2026-11-30-outbox-design.md`, PRs #53-#56). Supersedes the "Phase 2" section of the 2026-11-10 outbox design.

#13's three blockers are cleared: Admin authentication, Publisher Accounts and Unsubscribe have shipped, and the outbox is on `develop`. What remains is the entity, the operation that sends it, and a fan-out that survives large lists.

## The two things that break first

1. **The relay as built cannot carry bulk mail.** It claims 5 messages and sends them one at a time. At a realistic 100-300 ms per send that is 3-10 emails a second per instance: a 100 000-Subscriber Issue takes 3-9 hours and blocks nothing else only because of priority ordering. Bulk needs its own lane with concurrency (below), and preferably a batch endpoint on the email service.
2. **Bulk mail without RFC 8058 one-click unsubscribe is not deliverable.** Gmail and Yahoo (2024) and Outlook (2025) require `List-Unsubscribe` plus `List-Unsubscribe-Post: List-Unsubscribe=One-Click` from senders above 5 000 messages a day. Today's `POST /api/v1/subscriptions/unsubscribe` takes the token in a JSON body. A mailbox provider's one-click POST sends a form body `List-Unsubscribe=One-Click` to the URL in the header, so the token must be in that URL and the endpoint must accept that body. This ships before or with the first Issue, not after.

Everything else in this document is ordinary.

## Language (CONTEXT.md changes)

- **Issue** (*user decision, 2026-12-05: Issue, not Post*): one piece of writing a Newsletter sends to its Subscribers. It has a Subject and a Body. CONTEXT.md already says "Newsletter Issues" in Unsubscribe Token and in the Confirmation Request delivery rule. _Avoid_: post, edition, email, campaign, broadcast.
- **Send** (an Issue): to make an Issue go to the Newsletter's Subscribers. Deliberately not "Publish", which already means making a Newsletter Published; one verb with two meanings is the ambiguity AGENTS.md forbids. _Avoid_: publish, release, blast.
- **Issue Status**: **Draft** (editable, sent to no one), **Sending** (Send happened; its emails are being recorded and delivered), **Sent** (every email owed for it has been recorded in the outbox), **Cancelled** (stopped while Sending, or once Sent while emails are still pending; emails not yet delivered are Discarded). Cancelled is final.
- **Audience**: the Subscriptions an Issue is owed to: those to its Newsletter that were Confirmed at or before the moment of Send. Fixed at Send. A Subscriber who Confirms a minute later gets the next Issue, not this one.
- **Issue Email**: the Outbox Message that owes one Issue to one Subscription. It carries that Subscription's Unsubscribe Token in its link and its headers.

## Domain

`domain/newsletter/` owns Issues: an Issue belongs to one Newsletter, its rules depend on Newsletter Status and Subscription Status, and splitting it into its own context would make it depend on `newsletter` anyway.

```
Issue {
  id: IssueId,
  newsletter_id: NewsletterId,
  subject: IssueSubject,        // 1-200 chars, no control characters (it is an email subject)
  body: IssueBody,              // Markdown source, at most 100 KiB
  status: IssueStatus,          // Draft | Sending | Sent | Cancelled
  created: Stamp,               // who, when
  sent: Option<Stamp>,          // the moment of Send; defines the Audience
  cancelled: Option<Stamp>,
  rendition: Option<Rendition>, // HTML + text, frozen at Send
}
```

Rules:
- **Who may write and Cancel**: anyone who may manage the Newsletter (its owning Account, an Admin, an Owner).
- **Who may Send** (*user decision*, 2026-12-05): only the Newsletter's owning Account. Staff may write and Cancel Issues on a Publisher's Newsletter but never Send them; the Publisher keeps that capability. A Publisher may Send only while they may Publish (Review Status verified), the same gate as Publish, because it is what stops an unreviewed account mailing people. A staff-owned Newsletter is Sent by its owning staff Account.
- **Postal Address** (*user decision*, 2026-12-05): a new required field on the Publisher Profile, printed in every Issue Email's footer. Existing Profiles have none, so Send is refused ("add a Postal Address to your Publisher Profile") until it is set; it is also required to request review from now on. Changing it does not start a Re-review (only Legal Name and Organisation do). A staff-owned Newsletter has no Publisher Profile, so it uses `issues.platform_postal_address` (my call).
- **Send** requires the Issue to be Draft and the Newsletter to be Published. A Newsletter with no Confirmed Subscriptions can still Send; the Issue goes straight to Sent with an Audience of 0.
- **Edits and deletes** only in Draft. Once Sending, the content is immutable, so every recipient gets the same email and the relay can cache it.
- **Cancel** is allowed by anyone who may manage the Newsletter, while Sending, and once Sent for as long as any Issue Email is pending (*user decision*, 2026-12-31). It cannot recall what was already Delivered. It was first allowed only while Sending, but that lasts seconds, until the emails are recorded, while delivering them can take many minutes: a mistaken Send was usually past Cancelling before anyone noticed, and only Unpublishing the whole Newsletter stopped it. A Sent Issue with nothing pending is refused, so one that reached its whole Audience never reads Cancelled.
- **Rendering** happens once, at Send, through an `IssueRendererPort` (Markdown to sanitised HTML and plain text; raw HTML in the source is dropped). The domain never sees the Markdown crate. The rendition is stored with the Issue, so a later renderer change never alters an Issue already sent. Per-recipient substitution at delivery is limited to the Subscriber Name and the unsubscribe link.
- **Size**: Gmail clips messages over ~102 KB of HTML, so a rendition over 100 KiB is refused at Send with a clear error rather than delivered clipped.
- Every change is an Audit Event: `issue.created`, `issue.updated`, `issue.deleted`, `issue.sent`, `issue.cancelled`.

## Send and fan-out

### Rejected: one `INSERT ... SELECT` in the Send transaction

The 2026-11-10 design did this. It is atomic and simple, and fine to ~50 000 recipients. Past that, the Send request holds one transaction inserting hundreds of thousands of rows across three outbox indexes (seconds to tens of seconds at 1M), with WAL and replication lag to match, and a timeout rolls the whole Send back. The user asked for large lists to be a first-class concern, so this is the wrong default.

### Chosen: Send commits state, a fan-out worker records the emails in chunks

1. **Send** (request path, one transaction): lock the Issue, check the rules, store the rendition, set Sending and `sent`, write the Audit Event. No per-recipient work. Answers at once.
2. **Fan-out worker** (`inbound/worker/issue_fanout.rs`, every instance, like the relay): claims one Sending Issue with a lease (`FOR UPDATE SKIP LOCKED`, `fanout_claim_id`, `fanout_locked_until`; same fencing pattern as the outbox), then loops chunks of `fanout.chunk_size` (default 1 000). Each chunk is one transaction:
   ```sql
   INSERT INTO outbox_messages (id, kind, payload, payload_version, subject_id, priority, dedupe_key)
   SELECT gen_random_uuid(), 'newsletter_issue', jsonb_build_object('issue_id', $issue, 'subscription_id', s.id),
          1, s.id, 10, 'issue:' || $issue || ':' || s.id
   FROM subscriptions s
   WHERE s.newsletter_id = $newsletter AND s.status = 'confirmed' AND s.confirmed_at <= $sent_at
     AND s.id > $cursor
   ORDER BY s.id LIMIT $chunk
   ON CONFLICT (dedupe_key) WHERE dedupe_key IS NOT NULL DO NOTHING;
   -- then, fenced by the claim: UPDATE issues SET fanout_cursor = <last id>, audience_count = audience_count + n ...
   ```
   A crash replays at most one chunk, and `dedupe_key` makes the replay insert nothing. A chunk shorter than `chunk_size` ends the fan-out: the Issue becomes Sent.
3. **Cancel** while Sending sets Cancelled; the worker's fenced cursor update fails, it stops, and the delivery rule discards whatever was recorded but not yet sent. Once Sent there is no worker to stop, and the delivery rule alone does the rest.

Consequences:
- **Audience needs `subscriptions.confirmed_at`**, which does not exist. New nullable column set by Confirm, with a check `(status = 'confirmed') = (confirmed_at IS NOT NULL)` adjusted for Ended rows. Backfill existing Confirmed rows from `updated_at` (greenfield, so this is cosmetic).
- **New partial index** `subscriptions (newsletter_id, id) WHERE status = 'confirmed'` for the keyset scan.
- **New outbox column** `dedupe_key text NULL` with a partial unique index. Kind `newsletter_issue` is added to the `CHECK`. Payload: `{issue_id, subscription_id}` only. No address, no content.
- Rows appear in the outbox gradually, but the fan-out writes 1 000 rows in tens of milliseconds, so it stays ahead of delivery by orders of magnitude.

## Delivery

### Rule for `newsletter_issue`

| Discarded when, at send time | Dead when |
|---|---|
| the Subscription is no longer Confirmed (Unsubscribed, Removed, Closed); the Newsletter is not Published (Unpublished, which includes a Suspended Publisher's, or Deleted); the Issue is Cancelled | the Issue or Subscription doesn't exist |

This makes Unpublish, Suspension and Cancel a **kill switch**: the rest of a blast stops within the state cache's TTL. No Publisher-standing check is needed because Suspension already Unpublishes.

### A bulk lane in the relay

The relay already claims by kind. Run two loops in each instance:

| Lane | Kinds | Batch | Concurrency | Why |
|---|---|---|---|---|
| transactional | every kind but `newsletter_issue` | 5 | 1 (as today) | unchanged; a Confirmation Request never waits behind a blast |
| bulk | `newsletter_issue` | 100 | 16 | throughput |

- The startup lease check becomes `lease ≥ 2 × ceil(batch / concurrency) × send_timeout` per lane.
- The bulk handler loads the claimed batch's Subscriptions and Subscribers in **one query**, and caches each Issue's rendition and Newsletter Status for `bulk.state_ttl_seconds` (default 2; lowered from 30 on 2026-12-31, when Cancel began to work on a Sent Issue, because 30 s was long enough for a list of a few thousand to go out anyway). The kill switch's latency is the TTL plus the batch each instance has in hand, since a batch is checked once and then sent whole: about 1.5 s for 100 single sends, 16 at a time, at ~200 ms each, and up to 70 s if every send runs into its 10 s timeout. A shorter TTL costs one Issue read and one Newsletter read per TTL per instance.
- **Batch sends** (*user decision*: the email service will support them): the bulk lane builds the claimed batch's emails and hands them to the email service in one call (`IssueMailerPort::send_batch`), each message with its own `Idempotency-Key` (its row id). The service answers per message, and each row is completed with its own outcome, so one rejected address never fails the batch. A whole-call failure (timeout, 5xx, 429) is a retry of every message in it, which per-message keys make safe. Until the batch endpoint exists, the port's adapter falls back to concurrent single sends (16 in flight), so nothing waits on the email service.
- Throughput: single sends at 16 concurrent ~200 ms calls give ~80 a second per instance (100 000 in ~21 minutes); batches of 100 per call cut HTTP calls a hundredfold, and the email service's rate limit then governs.
- **Scale is unknown** (*user*, 2026-12-05), so the design is sized to degrade rather than to a number: fan-out cost is constant per chunk whatever the list size; the bulk lane's batch size and concurrency are configuration; an instance with `outbox.bulk.enabled: false` takes no bulk work; and a small list pays only for one extra worker tick. Nothing here has a cliff below ~5M Subscribers per Newsletter, where partitioning the outbox becomes worth doing.

### Throttling must not burn attempts

`attempts` is incremented at claim, and 10 attempts span ~1.5 h. A blast that meets the email service's rate limit would push thousands of rows towards Dead for no fault of theirs. Add `SendError::Throttled { retry_after }` (from 429 with `Retry-After`), completed as `RetryIn` that **refunds the attempt** (`attempts = attempts - 1`). The bulk lane also pauses claiming for `retry_after` after a throttle, so it backs off as a lane, not row by row. Transactional mail keeps today's handling of 429.

### Email service contract additions

On top of the outbox design's contract, the owned email service must:
- pass caller-supplied headers through: `List-Unsubscribe`, `List-Unsubscribe-Post`, `List-Id`;
- answer rate limiting with 429 and `Retry-After`;
- send bulk and transactional mail from separate streams (subdomain or IP pool), so a blast's spam complaints never sink Confirmation Requests (recommended, the service's concern);
- a batch endpoint with a per-message idempotency key and a per-message result (*user*: it will).

Confirmed by the user (2026-12-05): the service answers rate limiting with 429 and `Retry-After`, and passes `List-Unsubscribe` and the other caller-supplied headers through.

## Unsubscribe in every Issue Email

- **Body**: a visible link to the frontend's unsubscribe page carrying the Unsubscribe Token. The page POSTs; a GET never unsubscribes, so link scanners can't (the same reason as #33).
- **Headers**: `List-Unsubscribe: <https://<api>/api/v1/subscriptions/unsubscribe/one-click?token=...>` and `List-Unsubscribe-Post: List-Unsubscribe=One-Click`.
- **New endpoint** `POST /api/v1/subscriptions/unsubscribe/one-click?token=...` accepting `application/x-www-form-urlencoded` `List-Unsubscribe=One-Click`, calling the existing Unsubscribe. Always 200 for a well-formed request, so mailbox providers don't retry. It is the same Unsubscribe as today; only the transport differs.
- **Footer**: the Newsletter Name, why the reader gets it, and the owning Publisher's Postal Address (CAN-SPAM requires one). The Postal Address is read at send time with the rest of the cached Newsletter state.

## Outbox volume

- One row per recipient: a 1M-Subscriber Newsletter adds 1M rows per Issue. Retention already deletes in 1 000-row statements in a loop, so it keeps up, at the cost of autovacuum churn.
- Issue Email rows hold only ids, so a shorter retention for them (`outbox.bulk_retention_hours`, default 48) is safe and keeps the table small. Idempotency doesn't depend on the row: the email service keeps the key.
- Partitioning `outbox_messages` is deferred until a single Newsletter passes ~5M Subscribers. Noted, not built.
- Delivery counts per Issue (delivered/discarded/dead) are read from the outbox while rows exist; durable counters belong with metrics in #12.

## HTTP API

Publisher (`/api/v1/publisher/newsletters/{id}/issues`) and admin (`/api/v1/admin/newsletters/{id}/issues`), same handlers generic over the service port:

| Method | Path | |
|---|---|---|
| `POST` | `/issues` | create Draft |
| `GET` | `/issues`, `/issues/{issue_id}` | list (newest first, paged), get |
| `PATCH` | `/issues/{issue_id}` | edit Draft (subject, body) |
| `DELETE` | `/issues/{issue_id}` | delete Draft |
| `POST` | `/issues/{issue_id}/send` | Send; 202 with the Issue |
| `POST` | `/issues/{issue_id}/cancel` | Cancel while Sending, or Sent with emails pending |

A Newsletter the caller may not manage answers 404, as today.

## Configuration

```yaml
fanout:
  enabled: true
  chunk_size: 1000
  lease_seconds: 60
outbox:
  bulk:
    enabled: true
    batch_size: 100
    concurrency: 16
    state_ttl_seconds: 2
  bulk_retention_hours: 48
issues:
  max_body_bytes: 102400
  max_rendition_bytes: 102400
  unsubscribe_page_url: https://.../unsubscribe   # the frontend page
```

## Out of scope

Scheduled Sends (`available_at` already allows it later), a public web archive of Sent Issues, test sends to the author, images inside Issues, open/click tracking, per-Subscriber personalisation beyond the name, segments. Re-drive and metrics stay in #12.

## Rollout (stacked PRs, each building and keeping email flowing)

1. **Issues without sending**: entity, `issues` table, Markdown renderer adapter, CRUD in both APIs, the Publisher Profile's Postal Address, CONTEXT.md terms.
2. **Audience and one-click unsubscribe**: `confirmed_at`, the keyset index, the one-click endpoint, the email sender's header support.
3. **Send**: Send and Cancel, the fan-out worker, `newsletter_issue` kind and `dedupe_key`, delivery rule, bulk lane.
4. **Throttling**: `SendError::Throttled`, attempt refund, lane pause; bulk retention.

PR 3 must not merge without PR 2.

## Testing

- **Domain**: Issue state machine (edit only in Draft, Send gates, Cancel), the delivery rule's discard table, render size limit, against in-memory adapters.
- **Integration** (Postgres): the fan-out of 2 500 Confirmed plus Pending, Ended and late-Confirmed Subscriptions records exactly the Audience; a replayed chunk inserts nothing; two workers never fan out one Issue twice; a fenced cursor update after Cancel fails.
- **End to end** (wiremock email service): an Issue reaches every Confirmed Subscriber with distinct Unsubscribe Tokens in link and headers; Unpublish mid-send discards the rest; a 429 with `Retry-After` leaves `attempts` unchanged; a Confirmation Request recorded during a blast is delivered before the blast finishes; one-click POST unsubscribes.

## Open questions for the user

- ~~Q1~~ Decided 2026-12-05: Issue, with the verb Send.
- ~~Q2~~ Scale unknown; the email service will support batch sends. 429 with `Retry-After` and header pass-through confirmed.
- ~~Q3~~ Postal Address is a required Publisher Profile field.
- ~~Q4~~ Staff write and Cancel only; the owning Account Sends.
