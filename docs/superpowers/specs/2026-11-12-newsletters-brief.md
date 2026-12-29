# Newsletters: brief

Status: superseded by [the design](2026-11-14-newsletters-design.md), which is built.

Tracked in https://github.com/SanctumLabs/jarida/issues/14.

Project 2 of 4 (after Admin authentication, before Unsubscribe and Removal). This is not a design yet: it records what was decided while designing project 1, so the design for this project starts from it. Context: `docs/superpowers/specs/2026-11-12-admin-auth-design.md`.

**Depends on:** Admin authentication (creating a Newsletter is an Admin action and writes an Audit Event).

## Decided

- A `newsletters` table and a Newsletter entity. An Admin creates one with a **name** (unique), a **description** and optional **icon** and **banner** images. The server generates the **slug** from the name, and it never changes.
- Images are attached after creation through pre-signed uploads only: the server issues a pre-signed POST with content-length and content-type conditions and records the object key as pending, the client uploads directly to object storage, and the client calls a completion endpoint where the server HEADs the object before showing it. No background worker. No hotlinked URLs.
- A public read endpoint lists Newsletters for the frontend.
- Subscribing moves to `POST /newsletters/{id}/subscriptions`. `subscriptions` gains `newsletter_id`, existing rows go to one default Newsletter, and the confirmed-per-subscriber unique index and the latest-subscription index become per `(subscriber_id, newsletter_id)`.
- Current Subscription and Duplicate Subscription become per (Subscriber, Newsletter). Every Subscription is confirmed on its own; Confirmed means "agreed, from their inbox, to this Newsletter". Update `CONTEXT.md`, which says there is exactly one Newsletter.
- The confirmation email names the Newsletter. Confirm links work as now.
- **The first Subscriber Name given wins.** Subscribe never renames an existing Subscriber. This fixes the current behaviour where an unconfirmed Subscribe renames the Subscriber (`insert_subscription` and `renew_confirmation_request` write the new name), which multiple Newsletters would make reachable on someone else's Confirmed Subscriptions. Changing a name waits for Subscriber accounts.
- The Confirmation Request Limit stays per email address, across Newsletters, with the default unchanged. No batch subscribe.
- `newsletters`, `subscriptions` and `subscribers` (minus `name` and `email`) get change-record triggers, and every Admin write carries an Audit Event.

## Known breakages to fix in this project

- `find_latest_subscription` picks the Subscriber's latest Subscription across all Newsletters, so subscribing to A while B is Pending would renew B.
- The Duplicate check refuses B once A is Confirmed.
- `subscriptions_one_confirmed_per_subscriber_idx` blocks confirming a second Newsletter.

## Open

- What is the object store (S3, R2, GCS), and does local development use a stand-in such as MinIO?
- The Actor kind for public operations with no Account (Subscribe, Confirm).
