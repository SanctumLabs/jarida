# Publisher accounts: design

Status: draft for approval. Roadmap: the Publisher half of "Subscriber and Publisher accounts". Subscriber accounts stay in SanctumLabs/jarida#16.

Related issues:
- SanctumLabs/jarida#36: identity documents, deferred.
- SanctumLabs/jarida#37: several roles on one Account, deferred.
- SanctumLabs/jarida#13: posts and scheduling.

## Intent

Today only Admins run Newsletters. They are invited by an Owner, and any Admin can manage every Newsletter. People who want to run their own Newsletter have to ask an Admin.

A **Publisher** is someone who signs up, gets checked by an Admin, and then runs their own Newsletters without help: creating, editing, publishing, unpublishing, republishing, deleting and restoring them. A Publisher manages only their own Newsletters, never anyone else's, and may have as many as they like.

Posts, their schedule and their sending frequency are part of the same picture, but they belong to Newsletter Issue delivery (SanctumLabs/jarida#13). That project needs the outbox (SanctumLabs/jarida#11). This project gives Posts an owner and a publish state to build on.

## Goals

1. **Self-service sign-up.** Anyone can sign up as a Publisher with an email address and a display name, then verifies the email address and sets a password from the verification link before logging in.
2. **Publisher Profile and Admin review.** A Publisher submits a Profile. An Admin reviews it and verifies or rejects it, and the Publisher is emailed the outcome. A rejected Publisher can fix their Profile and ask for review again.
3. **Ownership.** Every Newsletter has an owning Account.
   - A Publisher can manage only the Newsletters they own.
   - Owners and Admins can manage any Newsletter.
4. **Publishing rights.**
   - A Publisher can create and edit Draft Newsletters from the moment their email address is verified.
   - Only a Verified Publisher who is not Suspended can publish.
5. **Unpublish.** A Published Newsletter can be unpublished and later republished.
   - Its Subscribers are kept.
   - While it is unpublished, nothing is sent and it is hidden from the public.
   - It can be edited.
6. **Re-review.** When a Verified Publisher changes their legal name or organisation, they go back for review. Their live Newsletters stay live meanwhile.
7. **Suspension.** An Admin can suspend a Verified Publisher, which unpublishes all their Newsletters while keeping the Subscribers, and can lift the suspension later.

## Non-goals

| Deferred | Where it goes |
|---|---|
| Posts, scheduling and sending frequency | SanctumLabs/jarida#13 |
| Identity documents for review | SanctumLabs/jarida#36 |
| One Account holding several roles (Admin and Publisher at once) | SanctumLabs/jarida#37 |
| Subscriber logins | SanctumLabs/jarida#16 |
| OAuth and magic-link login | Later |
| Publisher-to-Publisher transfer of a Newsletter | Not asked for |
| A frontend | None in this project |

## Anti-goals

The design has failed, even if it technically works, if any of these happen:

- A Publisher can see, edit or act on another Publisher's Newsletter, or on an Admin's. The one accepted exception is `409 NameTaken`, which reveals only that a Newsletter with that name exists.
- A Publisher who hasn't been verified, or who is Rejected or Suspended, gets a Newsletter in front of the public.
- Sign-up or verification reveals whether an email address already has an Account.
- An unpublished Newsletter sends anything, can be subscribed to, or loses Subscribers.
- A Publisher change escapes the audit trail.

## Decisions (agreed with the user)

**Accounts and review**
- A Publisher is a third Role on the existing Account (approach 1 below). Login, sessions, refresh tokens, password hashing, lockout and the audit trail are all reused.
- Anyone can sign up. The email address must be verified.
- An Admin reviews profile details only. Documents are deferred to SanctumLabs/jarida#36.
- The Admin checks identity and details, then verifies or rejects. The Publisher is notified of the outcome.
- A rejected Publisher keeps their Drafts, which stay unpublishable. They can fix their Profile and request review again, with no limit on how many times.
- Before review, a Publisher whose email address is verified can create and edit Draft Newsletters, but cannot publish.
- On a Verified Publisher, only changes to **legal name** or **organisation** trigger re-review. Their live Newsletters stay live, and re-review requests go to the front of the Admin review queue.

**Unpublishing**
- Unpublishing keeps the Subscribers and does not delete the Newsletter. Nothing is sent while it is unpublished.
- On republish, sending resumes. Posts scheduled during the unpublished period go out then; that behaviour belongs to SanctumLabs/jarida#13.
- An unpublished Newsletter can be edited: name, description and images.
- To the public, an unpublished Newsletter looks like a Draft: it is not listed, and get and subscribe answer `404`.
- A Pending Subscriber can still confirm, and Unsubscribe still works.
- Every unpublish and republish is audited.

**Admin powers and notifications**
- Admins can suspend a Verified Publisher, and can still manage any Newsletter.
- When an Owner removes a Publisher's Account, every Published Newsletter it owns is unpublished in the same transaction, and its Subscribers are kept.
- Newsletter names stay unique across all Publishers. `NameTaken` revealing that a name is in use is an accepted leak.
- Notifications are emails, sent the same way Invites are.

## Approaches

1. **Publisher as a third Role on the existing Account. Chosen.** `Role::Publisher` sits beside Owner and Admin.
   - It reuses everything project 1 built.
   - Trade-off: one person can't be both an Admin and a Publisher on one login (SanctumLabs/jarida#37).
2. **Separate Publisher accounts and logins.** This keeps Publishers fully apart from Admins, but duplicates the login stack: hashing, lockout, refresh tokens and audit. Every security fix would have to land twice. Rejected.
3. **One Account with several roles.** This is the most flexible, but every permission check and the existing one-role code would change for a case nobody has asked for. Deferred to SanctumLabs/jarida#37.

## Design

### Account and Role

- **Role.** `Role` gains `Publisher` (`publisher`).
  - `can_manage_admins` is false for Publishers.
  - `can_manage_newsletters` is replaced by an ownership-aware check (see Permissions).
  - Publishers cannot invite or remove Accounts.
- **Account Status** gains `Unverified`: signed up, email address not yet verified, may not log in. Publisher Accounts move from `Unverified` to `Active` when the email address is verified. `Removed` still means an Owner removed the Account. Admin and Owner Accounts never use `Unverified`.
- **Login.** Publishers use the existing `POST /api/v1/auth/login`, `refresh` and `logout`, with the same lockout rules. An `Unverified` Account gets the same response as a wrong password, so login reveals nothing.

### Sign-up and email verification

- **Sign-up.** `POST /api/v1/publishers/sign-up` with `{email, display_name}` always answers `202`, whatever happens.
  - **Email not in use:** creates an `Unverified` Publisher Account with no Credential, and an empty Publisher Profile holding the display name, then emails a verification link.
  - **Email used by an `Unverified` Publisher Account:** creates nothing and re-sends a fresh verification link, the same as resend. *My call.*
  - **Email used by any other Account:** creates nothing, and emails that address instead: "someone tried to sign up with your address; if it was you, log in; if you can't, contact the service operator." *User decision:* there is no self-service password reset yet, so the email does not promise one (follow-up issue).
  - Either way, the response does not reveal which case happened.
- **No password at sign-up.** The password is set at verification, as with accepting an invite. Whoever signs up with someone else's address never holds a password for that Account, so a later verification by the real owner cannot hand an attacker a working login (account pre-hijacking). *User decision.*
- **Password rules** are the existing ones from project 1.
- **Verification Token.**
  - An opaque single-use token, built and stored the same way Invite Tokens are.
  - It expires after `publishers.verification_expiry_hours`, default 24. *My call.*
  - The link is `<publishers.verification_url>?token=…`. That setting is validated the same way as `invite_url`, including https in production.
- **Verify.** `POST /api/v1/publishers/verify-email` with `{token, password}`. Two steps, as with accepting an invite: the email link opens a frontend page, the person chooses a password, and the page posts both.
  - It creates the Credential and moves the Account to `Active` in one transaction.
  - Answers: `200`; `400` for a password that breaks the rules; `404` for an unknown or used token; `410` for an expired one. A rejected password leaves the token unused.
- **Resend.** `POST /api/v1/publishers/resend-verification` with `{email}` always answers `202`. *My calls:*
  - It issues a new token only for an `Unverified` Publisher Account, and does nothing (no email) in every other case.
  - Sign-up and resend share one rate limit per address, like the Confirmation Request Limit (3 an hour), with new settings for the limit.

### Publisher Profile and review

**Profile fields.** One Profile per Publisher Account:

| Field | Required? | Notes |
|---|---|---|
| `display_name` | required | Shown publicly beside their Newsletters later |
| `legal_name` | required for review | |
| `organisation` | optional | |
| `website` | optional | Absolute http(s) URL |
| `description` | required for review | What they will publish |
| `country` | optional | ISO 3166-1 alpha-2 |

*My call:* the length limits follow the Newsletter values (names up to 100, description up to 2000). Each field is a value object.

**Review Status.** Kept on the Profile, separate from the Account Status:

| Status | Meaning |
|---|---|
| `not_submitted` | Signed up; the Profile has never been sent for review |
| `awaiting_review` | First review requested |
| `verified` | An Admin approved it. May publish. |
| `rejected` | An Admin rejected it, with a reason. Drafts only. |
| `awaiting_re_review` | Was Verified, then changed legal name or organisation. Live Newsletters stay live. |
| `suspended` | An Admin suspended a Verified Publisher, with a reason |

**Publisher endpoints.** All require a logged-in, `Active` Publisher.
- `GET /api/v1/publisher/profile` and `PATCH /api/v1/publisher/profile` read and edit the Profile.
  - A PATCH that changes `legal_name` or `organisation` while `verified` moves the status to `awaiting_re_review`.
  - Other edits never change the Review Status.
  - A PATCH while `suspended` is allowed but changes no status. A legal name or organisation change is flagged for re-review on reinstate.
- `POST /api/v1/publisher/profile/review` requests review.
  - Allowed from `not_submitted` (to `awaiting_review`) or `rejected` (to `awaiting_review`).
  - The required review fields must be present, otherwise `400` naming what is missing.
  - From any other status it answers `409`.

**Admin review endpoints.** Owners and Admins only; authentication runs first, as on every admin route.
- `GET /api/v1/admin/publishers?status=…` returns the review queue. `awaiting_re_review` comes first, then `awaiting_review`, each oldest first.
- `GET /api/v1/admin/publishers/{id}` returns the Profile, the Account's email and created time, and the Publisher's Newsletters (all statuses).
- `POST /api/v1/admin/publishers/{id}/verify` is allowed from `awaiting_review` or `awaiting_re_review`, to `verified`.
- `POST /api/v1/admin/publishers/{id}/reject` with `{reason}` is allowed from the same two statuses, to `rejected`. The reason is required, at most 1000 characters, and is sent to the Publisher. A rejection during re-review leaves their live Newsletters live. *My call:* rejecting a re-review keeps them live but blocks publishing more; suspension is the lever if they must come down.
- `POST /api/v1/admin/publishers/{id}/suspend` with `{reason}` is allowed from `verified`, `awaiting_re_review` or `rejected`, to `suspended`. *My call:* `rejected` is included, so a Publisher rejected out of re-review with Newsletters still live can be taken down. The Profile stores `status_before_suspend`. In the same transaction it unpublishes every Published Newsletter the Publisher owns. Subscribers are kept.
- `POST /api/v1/admin/publishers/{id}/reinstate` goes from `suspended` back to `status_before_suspend`. *My calls:*
  - If the legal name or organisation changed while suspended, it goes to `awaiting_re_review` instead.
  - Its Newsletters stay unpublished, and the Publisher republishes the ones they want.
- A transition from the wrong status answers `409`.

**Notifications.** These are emails through a new `PublisherNotifierPort`, implemented by the same senders as Invites (Resend and Log):
- verification link
- "already have an account"
- verified
- rejected, with the reason
- suspended, with the reason
- reinstated

Re-review submission sends nothing. *My call.*

### Newsletter ownership and permissions

**Ownership.**
- `newsletters.owner_id uuid NOT NULL REFERENCES accounts(id)`. The migration sets it to `created_by` for existing rows.
- Created Newsletters are owned by their creator.
- Ownership never changes in this project.

**Permissions.** One domain rule, `may_manage(account, newsletter)`:
- Owner and Admin may manage any Newsletter.
- A Publisher may manage only Newsletters whose `owner_id` is their Account, and only while their Account is `Active`.
- For a Newsletter the caller may not manage, every operation answers **`404`**, never `403`, so a Publisher cannot learn that someone else's Newsletter exists.

**Publishing rights** apply on top of management:
- **Owners and Admins:** publish, unpublish and republish anything.
- **Verified Publisher:** all three, on their own Newsletters.
- **`awaiting_re_review` Publisher:** may unpublish, but may not publish or republish. *My call:* "can't publish anything that isn't already live" also covers republishing.
- **`not_submitted`, `awaiting_review` or `rejected` Publisher:** may create, edit, delete and restore their Drafts, but may not publish or republish (`403`, "your publisher profile must be verified first"). *User decision:* any of them with Newsletters still live (for example after a re-review was rejected and resubmitted, or an Admin published one for them) may unpublish them, since taking content down is always safe.
- **`suspended` Publisher:** read-only. Create, edit, publish, republish, unpublish, delete and restore all answer `403`. They may log in and read.
- **Newsletter cap for unreviewed Publishers.** *User decision:* names are unique across the service, so an unreviewed Publisher may own at most `publishers.max_unreviewed_newsletters` (default 3, at least 1) Newsletters that are not Permanently Deleted; Drafts, Published, Unpublished and restorable Deleted ones all count. One more create answers `403`, "your publisher profile must be reviewed before you can create more newsletters". Reviewed Publishers, Owners and Admins are not capped. The datastore counts under a `FOR NO KEY UPDATE` lock of the Owner's Profile, taken before any Newsletter row, so concurrent creates cannot pass the cap together; every Publisher create also re-checks the standing under that lock.
- **Image uploads.** *User decision:* only a **reviewed** Publisher (`verified` or `awaiting_re_review`), and Owners and Admins, may start or confirm an Icon or Banner upload (`may_upload_images`), so the service gives no CDN hosting to someone no Admin has approved. An **unreviewed** Publisher (`not_submitted`, `awaiting_review` or `rejected`) gets `403`, "your publisher profile must be reviewed before you can upload images"; a `suspended` one keeps "does not allow changes". Removing an image needs only the right to write, so anyone may clean up.
- *My call:* Owners and Admins keep full override, including republishing a suspended Publisher's Newsletter. It is deliberate, and audited as the Admin.

**Routes.**
- *My call:* the existing newsletter handlers are also mounted under `/api/v1/publisher/newsletters/...`. It is the same use cases with the same DTOs.
- The service applies the permission rule, so the same code serves both scopes, but Publishers never call `/admin/...`.
- Admin routes stay Owner and Admin only, so a Publisher token gets `403` there.

**Names and slugs** stay unique across all Newsletters, whoever owns them, as today. Slugs are public and global. A Publisher creating or renaming onto a taken name gets `409 NameTaken`, which shows that a Newsletter with that name exists, whoever owns it and whatever its status. The user accepted this leak.

**Removing a Publisher's Account.** The existing Owner-only `DELETE /api/v1/admin/accounts/{id}` also works on Publisher Accounts. In the same transaction, removal:
- unpublishes every Published Newsletter the Account owns, keeping their Subscribers;
- records the removal's Audit Event first, followed by `newsletter.unpublished` per Newsletter with detail `reason: "owner_removed"`.

Drafts and Unpublished Newsletters stay as they are. Owners and Admins can still manage, delete or restore them. A removed Account can't log in, so its Newsletters can only come back through an Admin.

### Re-inviting a former Publisher

- An Owner's invite to the address of a Removed Publisher Account answers `409` and changes nothing. *User decision:* an invite must never turn a Publisher into an Admin.
- **Abandoned sign-ups.** *User decision:* an Unverified Publisher Account is *abandoned* when it has no live Verification Token (none unused, unreplaced and unexpired). Otherwise anyone could sign up an address and block Admin onboarding for it for ever.
  - An Owner's invite of an abandoned sign-up takes the Account over in one transaction, under the Account's row lock (which a resend and a verification also take): the Account becomes an Invited Admin with the same id, its `publisher_profiles` row is deleted (an Unverified Account cannot log in, so it owns no Newsletters; the write refuses one that does), its remaining tokens are marked replaced, the Invite is stored and sent, and the Audit Event is `account.invited` with detail `took_over: abandoned_publisher_sign_up`. `jarida_app` gets `DELETE` on `publisher_profiles` in its own migration.
  - An invite of an Unverified Publisher whose link is still live answers `409`, "this address has a pending publisher sign-up; try again after its link expires", and changes nothing. A resend that commits first leaves a live link, so the takeover waiting on it is refused: no live link is ever left on an Admin Account.
  - An invite of an Active or Removed Publisher stays `409 IsPublisher`.
  - Signing up again with an abandoned address sends a fresh link, as for any Unverified Publisher.

### Unpublish

- **Status.** `NewsletterStatus` gains `Unpublished`.
- **Transitions:**
  - `Published → Unpublished` (unpublish)
  - `Unpublished → Published` (republish)
  - `Draft → Published` (publish, as today)
- **Delete** is allowed from Draft, Published and Unpublished.
- **Restore** returns the Newsletter to the status it had when it was deleted. This replaces today's "Published if `published_at` is set". *My call:* the status is stored as `status_before_delete`.
- **Endpoints:** `POST …/{id}/unpublish`, and `POST …/{id}/publish` serves both publish and republish.
  - Unpublishing an Unpublished Newsletter is a no-op `200`, the same as publishing twice.
  - Unpublishing a Draft or Deleted Newsletter answers `409`.
- **Public view.** It is hidden from the public list, and get and subscribe answer `404`.
- **Subscriptions** are untouched: Confirm still works, Unsubscribe still works, and Removal still works.
- **Images and edits** are allowed while unpublished, as on a Draft.
- **Locking.** Unpublish takes `FOR NO KEY UPDATE` on the Newsletter row, like every other Newsletter write, so it serialises with Subscribe and Confirm.
- **Audit:** `newsletter.unpublished`, and `newsletter.published` for a republish, with details `{republish: "true"}`.

### Audit

Every new write records an Audit Event first, in the same transaction, with `jarida.actor` set.

**Actors:**
- The Publisher Account for their own actions.
- The Admin for review actions.
- The Publisher's own new Account for sign-up. *My call:* the Account is created in the same transaction as its event.

**New actions:**
- `publisher.signed_up`
- `publisher.email_verified`
- `publisher.profile_updated` (with the changed fields)
- `publisher.review_requested`
- `publisher.verified`
- `publisher.rejected` (with the reason)
- `publisher.suspended` (with the reason)
- `publisher.reinstated`
- `newsletter.unpublished`

**Change Records.** New tables get `record_change()` triggers. Excluded columns: the verification token hash, and the legal name in Change Records. *My call:* the legal name is personal data; Audit Event details record which fields changed, not their values.

### Settings

- `publishers.verification_expiry_hours`, default 24.
- `publishers.verification_url`, which is required, has no default, and must be https in production.
- `publishers.verification_requests_per_period` and `publishers.verification_request_period_minutes`, defaults 3 and 60.
- `publishers.max_unreviewed_newsletters`, default 3, at least 1. *User decision.*
- `publishers.sign_up_requests_per_ip` (default 10), `publishers.sign_up_ip_period_minutes` (default 60, at most 1440), `publishers.client_ip_header` (`none`, the default, `x_forwarded_for` or `forwarded`), `publishers.trusted_proxy_hops` (default 1, at least 1) and `publishers.max_sign_up_clients` (default 100 000, at least 1). *User decision:* the per-address limit cannot stop a script that sprays distinct addresses, so sign-up and resend share a per-client limit. Middleware on the two routes answers `429` with `Retry-After` before the body is read or any service work; a per-IP `429` says nothing about any Account, so it keeps the timing rule.
  - *User decision:* the client IP is the TCP peer unless `client_ip_header` names the one header the reverse proxies append to. Only that header is read: a client could otherwise inject the other one, which the proxies pass through. The client IP is the entry `trusted_proxy_hops` from the right; a missing or malformed header, too few entries, or an entry that is not an IP (`unknown`) falls back to the peer.
  - *User decision:* a client is an IPv4 address or an IPv6 `/64`, so one `/64` cannot take a fresh budget per address or fill the map.
  - The limiter lives in memory in the inbound layer, built once in `application.rs` and shared by every worker, so the limit is per server instance. It tracks at most `max_sign_up_clients` clients; when full it evicts expired windows, scanning only once the earliest window can have ended, and when every window is still running it refuses a new client (fail closed, a *User decision*) and logs it.
- *User decision:* a background task started from `application.rs` deletes `verification_requests` rows from before the per-address period every 15 minutes, through the access datastore port. It is aborted when the server stops.

### CONTEXT.md

**New terms:** Publisher, Publisher Profile, Review Status (and its values), Verification Token, Unpublished, Re-review, Suspension and Owner (of a Newsletter). Note that "Owner (Role)" and "owner of a Newsletter" are different things. *My call:* in code, use `owner_id` or "owning Account", and keep "Owner" for the Role.

**Corrections:**
- Admins no longer "run the Newsletters" alone.
- "Any Admin can manage every Newsletter" stays true.
- The Newsletter lifecycle gains Unpublished.
- Restore returns the Newsletter to its status before Delete.

## Constraints

**AGENTS.md conventions:**
- layering
- value objects parsed at the edge
- one error enum per operation
- `ApiV1::scope` app data
- `query!` with `.sqlx/`
- append-only migrations with grants
- audit-first transactions
- Conventional Commits
- CONTEXT.md in the same change

**Migrations:** they carry existing rows forward. `owner_id` comes from `created_by`, and `status_before_delete` for existing Deleted rows comes from `published_at`. A migration that changes rows in an audited table sets `jarida.actor`.

## Tests that matter

- **Isolation:** for every Newsletter endpoint, Publisher A gets `404` on Publisher B's Newsletter, and on an Admin's. Admins reach all of them.
- **Publishing gates:**
  - `not_submitted`, `awaiting_review` and `rejected` Publishers can create and edit Drafts but get `403` on publish.
  - `awaiting_re_review` Publishers can unpublish but not publish or republish.
  - Suspended Publishers can only read.
- **Sign-up and enumeration:**
  - Sign-up with an existing email answers `202` and creates nothing.
  - An Unverified login looks like a bad password.
  - Resend is rate-limited.
  - The verification token is single-use and expires.
- **Review flow:** sign up, verify, submit, reject (email has the reason), edit, resubmit, verify.
- **Re-review:** a legal name change moves the Publisher to `awaiting_re_review`, a website change does not, and their live Newsletters stay Published.
- **Suspension:** it unpublishes all their Published Newsletters in one transaction, keeps Subscribers, and Subscribe then answers `404`. Reinstating leaves them unpublished.
- **Unpublish:**
  - The public get and list hide it.
  - Subscribe answers `404`, while Confirm and Unsubscribe still work.
  - Republish brings it back.
  - Delete then Restore returns it to Unpublished.
  - Unpublish racing Subscribe serialises.
- **Audit:** no unmatched Change Records across the whole flow.

## Left to the builder

- Module and file layout within the conventions, and the error enum names.
- Whether the Profile lives in the `access` context or a new `publishing` context. *Lean:* `access`, beside Account.
- Exact email copy.
- Migration names.
- Whether the admin review list paginates. Mirror the existing admin list.
