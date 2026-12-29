# Unsubscribe and Removal: brief

Status: superseded by [the design](2026-11-19-unsubscribe-and-removal-design.md), which is built.

Tracked in https://github.com/SanctumLabs/jarida/issues/15.

Project 3 of 4 (after Newsletters). Not a design yet: it records what was decided while designing project 1. Context: `docs/superpowers/specs/2026-11-12-admin-auth-design.md`.

**Depends on:** Newsletters (an Unsubscribe is from one Subscription to one Newsletter) and Admin authentication (Removal is an Admin action).

## Decided

- Subscription Status gains ended states (Unsubscribed, Removed) with `ended_at`.
- A separate long-lived unsubscribe token per Subscription, stored hashed, usable without logging in (one-click `List-Unsubscribe`, RFC 8058). The Confirmation Token is not reused for this.

## Bugs to fix in this project (reachable once an ended state exists)

- Confirming an ended Subscription with an old Confirmation Token must be refused, not revive it. Today `service.rs` short-circuits only on Confirmed, and `Subscription::confirm` refuses only Expired.
- `Subscription::is_current` must mean "Confirmed, or Pending and not Expired", not `!is_expired`. Otherwise subscribing again after an Unsubscribe tries to renew the ended Subscription, the datastore refuses, and the user gets an error every time.

## Open

- Whether there is an "unsubscribe from everything" (a Subscriber-level suppression that new Subscribes respect; bounces and complaints would use it too).
- Newsletter issues are not sent yet, so the unsubscribe link has no email to travel in. Decide whether issue sending comes first.
