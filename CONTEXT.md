# Newsletter

Jarida lets people sign up to receive newsletters by email. This context owns which Newsletters exist, who is signed up to each and on what terms.

## Language

### People

**Newsletter**:
A publication people sign up to receive. There are many. It has a Newsletter Name, a Description, a Slug, and optionally an Icon and a Banner.
_Avoid_: list, mailing list, publication, channel

**Subscriber**:
A person known to the Newsletter by their Email Address and Subscriber Name. A Subscriber exists independently of whether they currently hold a Subscription.
_Avoid_: user, member, reader, contact, customer

**Subscriber Name**:
The name a Subscriber gave the first time they subscribed, used to address them. Subscribing again never changes it.
_Avoid_: subscription name, username, display name

**Email Address**:
Where a Subscriber receives the Newsletter. It identifies the Subscriber: no two Subscribers share one.
_Avoid_: email (on its own), contact, login

### Newsletters

**Newsletter Name**:
What a Newsletter is called: 1 to 100 characters, with no line breaks or other control characters, because it appears in email subjects. Unique among Newsletters that are not Permanently Deleted, ignoring letter case. Uniqueness spans every Newsletter, whoever owns it, so a Publisher refused a taken name learns that a Newsletter with that name exists; this leak of the name alone is accepted.
_Avoid_: title, label

**Slug**:
The URL-friendly form of the Newsletter Name, made once when the Newsletter is created and never changed, even when it is renamed. Unique on the same terms as the name. Public URLs use the Newsletter's id; the Slug is for the frontend's own use.
_Avoid_: handle, permalink, key

**Newsletter Status**:
Where a Newsletter is in its life: **Draft** (created, being prepared, invisible to the public), **Published** (listed publicly and open to Subscribes), **Unpublished** (taken down from Published, invisible to the public) or **Deleted**. A Deleted Newsletter is either restorable or Permanently Deleted.
_Avoid_: active, live, archived

**Publish**:
Someone who may manage the Newsletter making a Draft Newsletter Published. A Publisher may do so only while their Review Status is Verified. Publishing an Unpublished Newsletter again is a republish.
_Avoid_: launch, release, activate

**Restore Window**:
How long a Deleted Newsletter can be restored, counted from its deletion. It is configurable; the default is 30 days.
_Avoid_: retention period, grace period, undo window

**Unpublished**:
A Newsletter taken down from Published, by its Owner, an Admin, or because its Publisher was Suspended or removed. It is invisible to the public and open to no new Subscribes, and its Subscribers are kept. It can be Published again, if the person publishing may.
_Avoid_: archived, hidden, taken offline

**Restore**:
Someone who may manage the Newsletter bringing a Deleted Newsletter back within its Restore Window, to the status it had before it was Deleted (Draft, Published or Unpublished). Its Subscriptions return with it. Restoring a Newsletter to Published publishes it again, so a Publisher may do it only while they may Publish.
_Avoid_: undelete, recover, reinstate

**Permanently Deleted**:
A Deleted Newsletter whose Restore Window has passed. It cannot be restored, and its Newsletter Name and Slug are free.
_Avoid_: hard-deleted. A Permanently Deleted Newsletter is not necessarily Purged yet.

**Purged**:
A Permanently Deleted Newsletter that no one can find or list any more. Purging is what Closes its Subscriptions, and it cannot be undone. The System purges a Newsletter soon after its Restore Window passes (within about an hour); someone claiming its Newsletter Name or Slug before that purges it at once. Until then a Permanently Deleted Newsletter is still listed, and its Subscriptions stay Dormant. A long list of Subscriptions Closes over several steps, so some can stay Dormant for a moment after the purge.
_Avoid_: using it for Permanently Deleted, which is about the Restore Window

**Dormant Subscription**:
A Subscription to a Deleted Newsletter. Its Subscription Status is unchanged and it receives nothing.
_Avoid_: suspended, paused, inactive

**Newsletter Image**:
The **Icon** or the **Banner** of a Newsletter. An Icon is at most 1 MiB and a Banner at most 5 MiB; both are PNG, JPEG or WebP.
_Avoid_: logo, picture, cover

### Subscriptions

**Subscription**:
A Subscriber's standing request to receive one Newsletter. It is always in exactly one Subscription Status.
_Avoid_: sign-up, registration, membership

**Subscription Status**:
Where a Subscription is in its life: **Pending**, **Confirmed**, or one of the three Ended statuses, **Unsubscribed**, **Removed** or **Closed**. Expired is not a stored status: it is Pending with its Confirmation Window passed.
_Avoid_: state, stage

**Pending**:
A Subscription whose Email Address has not been confirmed yet. Nothing is sent to a Pending Subscription except the Confirmation Request.
_Avoid_: unconfirmed, inactive, new

**Confirmed**:
A Subscription whose Subscriber has agreed, from their inbox, to receive this Newsletter. Only Confirmed Subscriptions receive the Newsletter. The moment of Confirm is recorded, because an Issue's Audience is the Subscriptions Confirmed at the moment of Send.
_Avoid_: active, verified, enabled

**Unsubscribed**:
A Subscription its Subscriber ended themselves, by Unsubscribe. It is Ended and receives nothing.
_Avoid_: cancelled, opted out, inactive

**Removed** (Subscription status):
A Subscription an Admin ended, by Removal. It is Ended and receives nothing. Not the Account Status Removed, which is about an Account.
_Avoid_: banned, deleted, blocked

**Closed**:
A Subscription ended because its Newsletter was **Purged**. No one acted on it directly; it is Ended and receives nothing. A Permanently Deleted Newsletter's Subscriptions stay Dormant until it is purged: nothing closes them sooner. No email tells the Subscriber.
_Avoid_: cancelled, archived

**Ended**:
A Subscription that is Unsubscribed, Removed or Closed. An ending is final: no operation moves a Subscription out of it, and ending an Ended Subscription changes nothing. It records when it Ended. An Ended Subscription is never a Current Subscription.
_Avoid_: inactive, terminated, finished

**Confirmation Window**:
How long a Pending Subscription can wait to be Confirmed, counted from its latest Confirmation Request. It is configurable; the default is 24 hours.
_Avoid_: timeout, TTL, grace period

**Expired**:
A Pending Subscription whose Confirmation Window has passed. It can no longer be Confirmed.
_Avoid_: invalid, stale, lapsed

**Current Subscription**:
A Subscriber's Subscription to a Newsletter that is Confirmed, or Pending and not yet Expired. A Subscriber has at most one to each Newsletter.
_Avoid_: active subscription, live subscription

**Subscribed At**:
The moment a Subscription was first requested, when it became Pending. Subscribing again while Pending does not change it.
_Avoid_: created at, join date

**Confirmation Token**:
The secret given to a Subscription when it becomes Pending. Presenting it is how a Subscriber proves they received mail at their Email Address. It belongs to exactly one Subscription.
_Avoid_: verification code, activation key, confirmation link (the link only carries the token)

**Confirmation Request**:
The message owed to a Subscriber's Email Address each time they Subscribe, carrying a new Confirmation Token for their Pending Subscription. It is the only thing a Pending Subscription receives. Every Confirmation Request restarts the Confirmation Window, and the tokens from earlier ones keep working.
_Avoid_: welcome email, verification email, invite

**Confirmation Request Limit**:
How many Confirmation Requests a Subscriber can be sent within a rolling period, however many times they Subscribe, to whichever Newsletters, and whatever Subscriber Name they give. Subscribing past it is refused until enough earlier requests leave the period. It is configurable; the default is 3 an hour.
_Avoid_: rate limit, throttle, quota

### Actions and outcomes

**Subscribe**:
To ask to receive one Published Newsletter by giving a Subscriber Name and Email Address. Succeeding records a Confirmation Request, which names the Newsletter, as an Outbox Message for a Pending Subscription to it, in the same step as that Subscription's change. The email is sent afterwards, so Subscribe succeeds even while the email provider is down. The Pending Subscription is: the Subscriber's Current one to that Newsletter if it is Pending, or else a new one, for a new Subscriber or for the existing Subscriber with that Email Address. A Draft, Unpublished or Deleted Newsletter cannot be Subscribed to.
_Avoid_: register, sign up, create subscription, opt in

**Confirm**:
To prove ownership of the Email Address by presenting the Confirmation Token, moving a Subscription from Pending to Confirmed. Confirming a Subscription that is already Confirmed changes nothing; an Expired Subscription cannot be Confirmed, and nor can an Ended Subscription, nor can a Subscription to a Deleted Newsletter until it is Restored.
_Avoid_: verify, activate, validate

**Unsubscribe Token**:
The secret that lets a Subscriber Unsubscribe one Subscription. Each Subscription has its own, and it can be rebuilt at any time. It reaches Subscribers in the link and the `List-Unsubscribe` header of every Issue Email. It is distinct from the Confirmation Token: it never Confirms, and a Confirmation Token never Unsubscribes.
_Avoid_: unsubscribe link (the link only carries the token), opt-out code

**Unknown Token**:
A Confirmation Token that was never given to any Subscription. Confirming with one is refused.
_Avoid_: invalid token (a malformed token is not even a Confirmation Token), expired token (an Expired Subscription's token is still known)

**Unsubscribe**:
The Subscriber's own choice to end their Subscription. They make it on the unsubscribe page an email links to, or with their mailbox's own Unsubscribe button (one-click, RFC 8058); both are the same Unsubscribe.
_Avoid_: cancel, opt out, delete

**Removal**:
An Admin ending a Subscription. The Subscriber did not necessarily ask for it.
_Avoid_: ban, delete, unsubscribe (when an Admin did it)

**Removal Reason**:
What an Admin may say about why they made a Removal: up to 500 characters. It is kept in the Audit Event only and never shown to the Subscriber.
_Avoid_: note, comment, ban reason

**Admin Lookup**:
An Admin finding a Subscriber's latest Subscription to a Newsletter by Email Address, whatever its status, so they can see whether it has Ended before a Removal.
_Avoid_: search, find subscriber

**Duplicate Subscription**:
An attempt to Subscribe to a Newsletter with an Email Address whose Subscriber already has a Confirmed Subscription to that Newsletter. It is refused, never merged.
_Avoid_: conflict, already exists

### Issues

**Issue**:
One piece of writing a Newsletter sends to its Subscribers. It has a Subject (1 to 200 characters, no line breaks or other control characters, because it is an email subject) and a Body written in Markdown. Anyone who may manage the Newsletter may write one, while the Newsletter is not Deleted.
_Avoid_: post, edition, email, campaign, broadcast

**Issue Status**:
Where an Issue is in its life: **Draft** (being written; editable and deletable, sent to no one), **Sending** (Sent: its Issue Emails are being recorded and delivered), **Sent** (every Issue Email owed for it is recorded) or **Cancelled** (stopped by an Account while Sending, or once Sent while any Issue Email is still pending; or by the System when its Newsletter stops being Published while Sending; Issue Emails not yet delivered are Discarded). Cancelled is final, a Sent Issue can only become Cancelled, and only a Draft can be edited or deleted.
_Avoid_: published, scheduled, archived

**Send**:
To make an Issue go to its Newsletter's Subscribers. Only the Newsletter's owning Account may Send, and a Publisher only while they may Publish; an Admin may write and Cancel a Publisher's Issues but never Send them. Not "Publish", which means making a Newsletter Published.
_Avoid_: publish, release, blast

**Audience**:
The Subscriptions an Issue is owed to: those to its Newsletter that were Confirmed at or before the moment of Send. No Subscription joins it after Send; one that ends before its Issue Email goes out leaves it (the email is Discarded).
_Avoid_: recipients, list, segment

**Issue Email**:
The Outbox Message that owes one Issue to one Subscription. It carries that Subscription's Unsubscribe Token, and its owning Publisher's Postal Address in the footer. Issue Emails yield to every other Outbox Message: a Confirmation Request recorded during a large Send still goes out first. One goes out only while its Issue is not Cancelled, its Subscription is still Confirmed and its Newsletter is still Published; otherwise it is Discarded.
_Avoid_: newsletter email, blast email

**Delivery Counts**:
How many of an Issue's Issue Emails are pending, Delivered, Discarded and Dead. Once the Issue is Sent they add up to its Audience, also if it is Cancelled after that, and they are kept after the Issue Emails themselves are deleted.
_Avoid_: stats, analytics, open rate

### Delivery

**Outbox Message**:
An email the application owes someone, such as a Confirmation Request or an Invite. It is recorded in the same step as the change that made it owed, and delivered after. Every Outbox Message leaves the application.
_Avoid_: event, job, task, notification

**Delivered / Discarded / Dead**:
An Outbox Message's end. Delivered means the email provider accepted it. Discarded means that by the time it was due, the rules said not to send it. Dead means it could not be delivered and will not be tried again, unless an Admin Re-drives it.

**Re-drive**:
An Admin making Dead Outbox Messages due again, under the same ids. They are delivered like any other, so one whose time has passed is Discarded. A message old enough that the email provider may have forgotten it is held back, because a second copy might be sent, unless the Admin accepts that.
_Avoid_: retry (the relay's own), resend (a new Invite or verification email), replay

**Review Email**:
The Outbox Message that tells a Publisher an Admin Verified, rejected, Suspended or Reinstated them. It is recorded in the same step as the review, in the order the reviews of one Profile happen. One that is still unsent when a newer Review Email for the same Account is recorded is Discarded as superseded, so a Publisher never hears a stale decision after the current one. One already Delivered cannot be recalled: then both arrive, in order.
_Avoid_: notification, review notice

### Access

**Account**:
Someone who can log in to the API. It has an Email Address, a role (Owner, Admin or Publisher) and an Account Status.
_Avoid_: user, login, member

**Owner**:
The role that manages Admins. There is always at least one Owner.
_Avoid_: superuser, root, administrator

**Admin**:
The role for people who run the service, and an Account. An Admin may manage every Newsletter, review Publishers, and act on Subscriptions other than their own. An Owner can do everything an Admin can, so "Admin" in prose means anyone with Admin permissions, Owners included. In code, Owners and Admins together are "staff" (`Role::is_staff`). The admin API (`/api/v1/admin/...`) is for staff only, so a Publisher is refused there whatever they ask for.
_Avoid_: operator, moderator

**Account Status**:
Where an Account is in its life: **Unverified** (a Publisher signed up and has not verified their Email Address; has no password yet and may not log in), **Invited** (an Invite was sent and no password is set yet), **Active** (may log in) or **Removed** (an Owner removed them; may not log in). Only Active Accounts can log in or act. Owners and Admins are never Unverified. Suspension is not an Account Status: it belongs to the Publisher Profile.
_Avoid_: state, enabled, disabled, suspended

**Publisher**:
The role for people who write their own Newsletters, and an Account. They sign up themselves, verify their Email Address and fill in a Publisher Profile. A Publisher manages only the Newsletters they own, and may publish them only once an Admin has Verified their Profile. They do so through the Publisher API (`/api/v1/publisher/...`), which is for Publishers only, as the admin API is for staff only.
_Avoid_: author, writer, creator, user

**Owner (of a Newsletter)**:
The Account that created a Newsletter and may manage it. Not the Owner role: in code say `owner_id` or "owning Account", and keep "Owner" for the role.
_Avoid_: author, creator

**Publisher Profile**:
What a Publisher tells the Admins about themselves: a Display Name (required, shown publicly beside their Newsletters later), a Legal Name, a Description and a Postal Address (all required for review), and optionally an Organisation, a Website and a Country. One per Publisher Account. It carries the Review Status.
_Avoid_: publisher account, publisher details, bio

**Review Status**:
Where a Publisher Profile is in review, apart from the Account Status: **not_submitted** (never sent for review), **awaiting_review** (first review requested), **verified** (an Admin approved it; may publish), **rejected** (an Admin rejected it, with a reason; may not publish), **awaiting_re_review** (was verified, then changed Legal Name or Organisation; live Newsletters stay live) or **suspended** (an Admin suspended the Publisher, with a reason; read-only). Every Review Status but suspended may Unpublish its own live Newsletters; only verified may Publish.
_Avoid_: approval status, verification status (Verification is about the Email Address)

**Reviewed Publisher**:
A Publisher whose Review Status is verified or awaiting_re_review: an Admin has looked at them and approved them, even if an edit since awaits a second look. Only a Reviewed Publisher may upload Newsletter Images.
_Avoid_: approved publisher, trusted publisher

**Unreviewed Publisher**:
A Publisher whose Review Status is not_submitted, awaiting_review or rejected: no Admin has approved them. They may write Drafts but may not upload Newsletter Images, and may own only a few Newsletters (the Unreviewed Newsletter Cap), since Newsletter Names are unique across the service. A suspended Publisher is neither Reviewed nor Unreviewed: they may only read.
_Avoid_: new publisher, unverified publisher (Unverified is an Account Status)

**Unreviewed Newsletter Cap**:
How many Newsletters that are not Permanently Deleted an Unreviewed Publisher may own: Drafts, Published, Unpublished, and Deleted ones still within their Restore Window. Creating one more is refused until an Admin reviews them. It is configurable; the default is 3.
_Avoid_: quota, newsletter limit

**Postal Address**:
Where a Publisher can be reached by post, printed in the footer of every Issue Email they Send, as anti-spam law (CAN-SPAM) requires. Free text up to 300 characters, line breaks allowed. Required to request review and to Send; changing it never starts a Re-review.
_Avoid_: address (on its own), mailing address

**Re-review**:
A second review of a Verified Profile that changed its Legal Name or Organisation. Other changes never start one. While Suspended, such a change is remembered and reinstating goes to awaiting_re_review.
_Avoid_: re-verification, recheck

**Review Queue**:
The Publisher Profiles waiting for an Admin: those awaiting_re_review first, then those awaiting_review, each oldest request first. Profiles of Removed Accounts, and of Accounts that are no longer Publishers, are left out. An Invite never turns a Publisher into an Admin, but an Account invited back as an Admin before that rule keeps its old Profile. An Admin may instead list the Profiles in one Review Status (`?status=`), oldest request first.
_Avoid_: inbox, backlog, pending list

**Viewed Version**:
The version of a Publisher Profile that an Admin was shown when they opened it. Every stored change to the Profile makes a new version. An Admin verifies or rejects only the Viewed Version: if the Profile changed since they opened it, the review is refused and they look again, so they never approve details they did not see. Suspending and Reinstating are safety actions and need no Viewed Version. In the API, `version` and `expected_version`.
_Avoid_: revision, etag, stale profile

**Publisher Standing**:
A Publisher's Review Status as read when their request is authenticated. It is read again on every request, so a Suspension applies at once to tokens already issued.
_Avoid_: permissions, publisher status

**Suspension**:
An Admin taking a Verified, awaiting_re_review or rejected Publisher out of action, with a reason. Their Published Newsletters are Unpublished, their Subscribers are kept, and they may only read. Reinstating returns the Profile to the Review Status it had, and its Newsletters stay Unpublished for the Publisher to republish.
_Avoid_: ban, block, disable, removal (that is an Owner removing an Account)

**Reinstate**:
An Admin lifting a Suspension. The Profile returns to the Review Status it had before, or to awaiting_re_review if its Legal Name or Organisation changed while Suspended. The Publisher's Newsletters stay Unpublished until they republish them.
_Avoid_: restore (that is for a Deleted Newsletter), unsuspend, unban

**Verification Token**:
The secret mailed to an Unverified Publisher to prove they own their Email Address. It is used once, expires, and is stored hashed like an Invite Token. Like an Invite Token it is derived from the id of the Outbox Message that owes its email, when sign-up or resend records that message (only its digest is stored), and derived again when the email is sent. Presenting it, with the password the Publisher chooses then, makes the Account Active. Sign-up takes no password, so whoever signs up with an address cannot hold its login.
_Avoid_: activation code, verification link (the link only carries the token), Confirmation Token (that is for Subscriptions)

**Verification Request Limit**:
How many verification emails an Email Address can ask for within a rolling period. Sign-up and resend share it. An address over it gets no email (no Outbox Message is recorded), and the caller is told nothing different. A new address still gets its Account, with a token no email carries. Below it, every sign-up records an Outbox Message: a verification email for a new or Unverified address, and an already-registered email for any other Account. That email is sent to any Account that is not Removed, whatever its Role, so a Publisher, an Admin or the Owner is warned; for a Removed Account it is Discarded.
_Avoid_: resend limit

**Review Reason**:
The text an Admin gives when rejecting or suspending a Publisher, required and at most 1000 characters. It is mailed to the Publisher in the Review Email, copied into its Outbox Message as written, and kept in the Audit Event. In code, `Reason`.
_Avoid_: Removal Reason (that is for ending a Subscription), note, comment

**Credential**:
How an Account proves who it is. Only the password kind exists now; OAuth is a later kind.
_Avoid_: login, auth

**Invite**:
The Owner's offer to make someone an Admin, owed by email. Issuing one stores it and records its email as an Outbox Message in the same step, so inviting succeeds even while the email provider is down; the email follows. It carries an Invite Token. The address of an Active or Removed Publisher Account cannot be invited: an Invite never turns a Publisher into an Admin. The one exception is an Abandoned Sign-up, which an Invite takes over.
_Avoid_: signup link, registration

**Abandoned Sign-up**:
An Unverified Publisher Account with no live Verification Token: none is unused, unreplaced and unexpired. No one ever proved they hold its Email Address, so it blocks nothing: signing up again sends a fresh link, and an Owner's Invite takes it over, turning it into an Invited Admin and deleting its Publisher Profile. The takeover is recorded as `account.invited` with the detail `took_over: abandoned_publisher_sign_up`, not as an action of its own, since what happened is an Invite. While a link is live the Invite is refused.
_Avoid_: expired account, stale sign-up

**Invite Token**:
The secret in an Invite. It is used once, expires, is stored hashed and is revoked when superseded. It is derived from the id of the Invite's Outbox Message when the Invite is issued (only its digest is stored), and derived again when the email is sent, so the only place it exists is that email.
_Avoid_: activation code, invite link (the link only carries the token)

**Session**:
One login. It lasts as long as its chain of refresh tokens. Logging out ends a Session.
_Avoid_: connection, token

**Actor**:
Who performed an action: an Account, the CLI, a Subscriber acting through Subscribe, Confirm or Unsubscribe, or the System finishing work an Actor started (the fan-out marking an Issue Sent).
_Avoid_: user, caller

**Audit Event**:
The application's record that an Actor did something to a resource at a time.
_Avoid_: log entry, audit log

**Change Record**:
The database's record that a row in an audited table was inserted, updated or deleted, whoever did it.
_Avoid_: audit event (that is the application's record), history row

## Relationships

- A **Newsletter** has many **Subscriptions**. A **Subscriber** can hold **Subscriptions** to many **Newsletters**.
- A **Newsletter** starts **Draft**, becomes **Published**, can be **Unpublished** and **Published** again, and can be **Deleted** from any of these. A Deleted Newsletter can be **Restored** until its **Restore Window** passes, after which it is **Permanently Deleted**. Its **Subscriptions** are **Dormant** while it is Deleted.
- A **Subscriber** has many **Subscriptions** over time, but at most one **Current Subscription** to each **Newsletter**.
- A **Subscription** starts **Pending**. It becomes **Confirmed** if the Subscriber **Confirms** within the **Confirmation Window**, or **Expired** if not. A Pending or Confirmed Subscription ends by **Unsubscribe**, **Removal** or **Closing**.
- Once their Subscription has ended or Expired, a **Subscriber** may **Subscribe** again, which creates a new **Subscription**. This holds after a **Removal** too. Their **Subscriber Name** stays the one they first gave.
- Each **Subscribe** sends one **Confirmation Request**, including while the **Subscription** is still **Pending**, so a Subscriber whose request never reached them can ask again. The **Confirmation Request Limit** caps how often.
- A **Confirmation Token** keeps identifying its **Subscription** after it is **Confirmed** or **Expired**, so presenting it again is never an **Unknown Token**.
- An **Account** has one role, **Owner**, **Admin** or **Publisher**, and one **Account Status**. An **Owner** sends an **Invite** to make someone an **Admin**; the **Account** is **Invited** until its **Invite Token** is used with a password, then **Active**.
- A **Publisher** signs up and is **Unverified** until their **Verification Token** is used with a chosen password, then **Active**. Their **Publisher Profile** starts **not_submitted**; requesting review moves it to **awaiting_review**, and an **Admin** **Verifies** or rejects it. Only a **verified** **Publisher** may **Publish**; any **Publisher** but a **suspended** one may **Unpublish** their own live **Newsletters**, since taking content down is always safe.
- A **Newsletter** has one **Owner (of a Newsletter)**. A **Publisher** manages only their own **Newsletters**; **Owners** and **Admins** manage them all, and a **Newsletter** its caller may not manage answers as if it did not exist.
- Logging in starts a **Session**. Every change made on an **Actor**'s behalf produces an **Audit Event**; the database separately keeps a **Change Record** of each change to an audited row.
- **Unsubscribe** and **Removal** both end a **Subscription**. What tells them apart is who acted: the **Subscriber** or an **Admin**. **Closing** is the third ending: it happens when the **Newsletter** is **Purged**, not when it is Permanently Deleted (a Permanently Deleted Newsletter's Subscriptions stay Dormant until then), and no one acts on the Subscription.

## Example dialogue

> **Dev:** "Ursula subscribed yesterday and hasn't clicked the confirmation link. Does she get today's issue?"
> **Domain expert:** "No, her Subscription is still Pending. Only Confirmed Subscriptions receive the Newsletter."
>
> **Dev:** "A Publisher changed their Legal Name after an Admin verified them. Can they still publish?"
> **Domain expert:** "No. Their Profile is awaiting_re_review, so their live Newsletters stay live but they can only Unpublish until an Admin Verifies it again."
>
> **Dev:** "An Admin took Ursula off the Newsletter. Is that an Unsubscribe?"
> **Domain expert:** "No, that's a Removal. Only Ursula can Unsubscribe."
>
> **Dev:** "Ursula never clicked her link and subscribed again two days later. Duplicate Subscription?"
> **Domain expert:** "No. Her first Subscription Expired after 24 hours, so she has no Current Subscription. She gets a new Pending one, and she's still the same Subscriber."
>
> **Dev:** "Ursula subscribed an hour ago, but the email never arrived, so she subscribed again. Duplicate Subscription?"
> **Domain expert:** "No. It's the same Pending Subscription; she gets another Confirmation Request, and her Confirmation Window starts again from it."
