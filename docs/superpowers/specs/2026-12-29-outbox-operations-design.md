# Outbox operations: seeing and recovering failed email

Status: proposed 2026-12-29, awaiting the user's review. Implements what is left of SanctumLabs/jarida#12 on top of the outbox (`2026-11-30-outbox-design.md`) and Issues (`2026-12-05-issues-design.md`). Retention, the first item of #12, already shipped with the outbox.

## The problem

Every email now goes through the outbox, so a failure no longer reaches the person who caused it: Subscribe, Invite and Send all answer 2xx whatever happens to the email. Today the only trace is a log line per Dead message. Nobody can see a backlog, nobody can send a Dead message again without writing SQL, and once an Issue's rows pass their 48 hours nobody can say how much of it arrived.

## Findings that shape the design

1. **The age of the oldest *due* message, which #12 asks for, does not show an email service outage.** A failed attempt moves `available_at` into the future, so during an outage every message is waiting for a retry and almost none is due. That number shows a relay that is stopped or too slow, and nothing else. An outage shows in the age of the oldest *pending* message and the number of messages *retrying*. All three are needed.
2. **"Any Dead rows" is a useless alarm.** Mistyped addresses are rejected every day, and Dead rows are kept for 30 days, so the alarm would never clear. The signal is how many died *recently*.
3. **A re-drive can send a second copy.** "Retries exhausted" includes timeouts, where the email service may have accepted the message. Within its key retention (24 h) the same id is a no-op there; after it, the same id is a new email. The status alone cannot tell which Dead messages are safe, but their age can.
4. **Re-driving one message at a time does not recover a blast.** An outage of about 1.5 h during a Send can leave tens of thousands of Dead Issue Emails.
5. **Counting deliveries as they happen would make one row the hot spot of a blast.** Every completion on every instance would update the same counter.

## 1. Visibility

`OutboxDatastore::stats()` reads, in one query, per lane (transactional, bulk):

| Figure | Meaning | Shows |
|---|---|---|
| `pending` | not finished | backlog |
| `retrying` | pending after at least one failed attempt | the email service failing |
| `oldest_due_seconds` | how long the longest-due unclaimed message has waited past `available_at` | the relay stopped or too slow |
| `oldest_pending_seconds` | age of the oldest pending message | an outage |
| `dead` | Dead and still kept | what a re-drive could reach |
| `dead_last_hour` | died in the last hour | a new failure |

They are exposed twice:

- **`GET /metrics`**, in the Prometheus text format, read from the database at each scrape. The values are the whole deployment's, so every instance reports the same: aggregate with `max`, never `sum`. It needs `Authorization: Bearer <monitoring.metrics_token>`, and answers 404 while no token is configured, because it is served on the public port.
- **A check each minute on every instance**, logged at `warn` when a threshold is crossed. This gives alerting from logs alone to a deployment with no Prometheus.

```yaml
monitoring:
  # metrics_token: at least 32 bytes; APP_MONITORING__METRICS_TOKEN. Unset: /metrics is 404.
outbox:
  alerts:
    check_interval_seconds: 60
    oldest_due_seconds: 300                  # either lane
    transactional_oldest_pending_seconds: 600
    dead_per_hour: 10                        # either lane
```

The bulk lane has no `oldest_pending` threshold: a large Send legitimately has old pending rows.

**Prometheus text rather than OpenTelemetry.** Every figure is a gauge read from Postgres, and the text format for gauges is a few lines, so this adds no dependency. OpenTelemetry earns its weight once there are traces and in-process histograms to export, and an OTel collector can scrape this endpoint in the meantime. Cheap to replace: the figures come from one port method.

**Where alerts are delivered** (pager, email, chat) belongs to the monitoring stack, not to Jarida.

## 2. Re-drive

Staff only (Owner and Admin), under `/api/v1/admin/outbox`:

| Method | Path | |
|---|---|---|
| `GET` | `/dead?kind=&issue_id=&before=&limit=` | Dead messages, newest first, keyset-paged by `seq`: id, kind, subject id, Issue id, attempts, reason, last error, when recorded, when it died, and whether a re-drive is `duplicate_safe`. Never an address, payload or token. |
| `POST` | `/dead/redrive` | `{"ids": [...]}` (at most 100) or `{"kind": ..., "issue_id": ...}` (`issue_id` alone means its Issue Emails), plus `accept_duplicates` (default `false`). Answers `{redriven, held_back, more}`. |

- A re-drive sets the row back to `pending`, `attempts = 0`, due now, and clears its outcome. **The id stays the same**: it is the idempotency key, and invite and verification tokens are derived from it. `last_error` is kept for whoever looks next.
- **No rule is bypassed.** The relay delivers a re-driven message like any other, so everything checked at send time still applies: Unsubscribed, Newsletter not Published, Issue Cancelled, Invite expired or replaced, review email superseded. An old Confirmation Request or Invite will mostly end Discarded, which is right.
- **Duplicates.** A message is `duplicate_safe` while the whole retry schedule, started now, still ends inside the email service's key retention counted from `created_at`. That is `RetrySchedule::refund_window(0)`, the bound throttle refunds already use, about 21 hours with the default settings. `created_at` is never later than the first attempt, so the bound errs towards safe. Older messages are left alone and counted in `held_back`, unless the caller sends `accept_duplicates: true`.
- **Fresh mail first.** A re-driven transactional message gets priority 5, after new ones (0) and before Issue Emails (10). The transactional lane sends one message at a time, oldest due first, so without this a re-drive of thousands of Confirmation Requests would hold up every new one for as long as it took.
- **By filter**, one call re-drives at most 10 000 messages in one transaction and says whether there are `more`. A filter needs at least a `kind`: there is no "everything".
- **Audited**: one Audit Event `outbox.redriven` per call that changed anything, in the same transaction, naming the Actor, the count, the filter or ids, and `accept_duplicates`.
- **Concurrency**: the update is conditional on `status = 'dead'`, so two Admins re-driving the same message do it once. A stale relay cannot complete it: a Dead row has no claim.

## 3. Durable delivery counts per Issue

`GET /newsletters/{id}/issues/{issue_id}/delivery`, in the Publisher and admin APIs: `{audience, pending, delivered, discarded, dead}`.

- Counted from the outbox while the rows exist. **When retention deletes Issue Emails, the same statement adds their numbers to the Issue's `issue_fanouts` row.** A figure is the folded number plus the live count. The counts stay exact, a blast has no hot row, and a re-drive needs no correction because Dead rows are only folded when they are deleted for good.
- Invariant, tested: `pending + delivered + discarded + dead = audience`, before and after retention.
- `outbox_messages.issue_id`, a stored generated column over the payload with an index on `(issue_id, status)`, serves this and the re-drive filter. It is a separate endpoint so that listing Issues never counts a million rows.

## 4. A Dead invite or verification email

**Shown, not emailed.** An email about email failing is lost in the very outage it reports. `GET /admin/accounts`, which only an Owner can read, gains `invite_email` (`pending`, `delivered`, `discarded` or `dead`, `null` once the row is deleted) for Invited Accounts, next to the resend action that fixes it. It is the email of the current Invite only (neither used nor revoked, but an expired one counts, or a long outage would hide its own Dead invites): a Dead row outlives a Delivered one, so "the newest invite email" would later show an old Dead one again. A Dead verification email is in the Dead list by kind; the Publisher, who is waiting for it, can already ask for another.

## 5. Releasing claims when an instance stops

A stop lets the tick in hand finish. If the orchestrator's grace period ends first, up to 4 unsent transactional messages lose an attempt and wait out a 120 s lease. On stop, the transactional lane now finishes the message in hand and releases the rest: lease cleared, attempt given back. The bulk lane sends its whole batch at once, so it has nothing unsent to release, and it keeps finishing the batch. To make this possible the transactional lane completes each message before it starts the next, instead of all of them after the last send, so a crash also leaves fewer sent messages unrecorded.

This is the least valuable item here, so it comes last.

## Not in scope

- **Cancel after the fan-out.** Cancel works only while an Issue is Sending, and an Issue becomes Sent when its emails are *recorded*, which takes seconds, not when they are delivered, which can take many minutes. So Cancel cannot stop most of a blast, or a re-drive; Unpublish can. This is how the approved Issues design defines Sent, so changing it is the user's decision. *Decided 2026-12-31: Cancel works until the emails are delivered; see "Cancel" in the [Issues design](2026-12-05-issues-design.md).*
- In-process rates and latency histograms, dashboards, a Dead-message UI.

## Rollout: stacked pull requests

1. This design, `stats`, `/metrics`, the threshold check.
2. The Dead list and re-drive, with `issue_id`.
3. Delivery counts per Issue.
4. `invite_email`, and releasing claims on stop.
