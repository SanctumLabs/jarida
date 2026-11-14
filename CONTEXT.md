# Newsletter

Jarida lets people sign up to receive a newsletter by email. This context owns who is signed up and on what terms.

## Language

### People

**Newsletter**:
The publication people sign up to receive. There is exactly one.
_Avoid_: list, mailing list, publication

**Subscriber**:
A person known to the Newsletter by their Email Address and Subscriber Name. A Subscriber exists independently of whether they currently hold a Subscription.
_Avoid_: user, member, reader, contact, customer

**Subscriber Name**:
The name a Subscriber gave the last time they subscribed, used to address them.
_Avoid_: subscription name, username, display name

**Email Address**:
Where a Subscriber receives the Newsletter. It identifies the Subscriber: no two Subscribers share one.
_Avoid_: email (on its own), contact, login

### Subscriptions

**Subscription**:
A Subscriber's standing request to receive the Newsletter. It is always in exactly one Subscription Status.
_Avoid_: sign-up, registration, membership

**Subscription Status**:
Where a Subscription is in its life: **Pending** or **Confirmed**.
_Avoid_: state, stage

**Pending**:
A Subscription whose Email Address has not been confirmed yet. Nothing is sent to a Pending Subscription except the Confirmation Request.
_Avoid_: unconfirmed, inactive, new

**Confirmed**:
A Subscription whose Subscriber has proved they own the Email Address. Only Confirmed Subscriptions receive the Newsletter.
_Avoid_: active, verified, enabled

**Confirmation Window**:
How long a Pending Subscription can wait to be Confirmed, counted from its latest Confirmation Request. It is configurable; the default is 24 hours.
_Avoid_: timeout, TTL, grace period

**Expired**:
A Pending Subscription whose Confirmation Window has passed. It can no longer be Confirmed.
_Avoid_: invalid, stale, lapsed

**Current Subscription**:
A Subscriber's Subscription that is Confirmed, or Pending and not yet Expired. A Subscriber has at most one.
_Avoid_: active subscription, live subscription

**Subscribed At**:
The moment a Subscription was first requested, when it became Pending. Subscribing again while Pending does not change it.
_Avoid_: created at, join date

**Confirmation Token**:
The secret given to a Subscription when it becomes Pending. Presenting it is how a Subscriber proves they received mail at their Email Address. It belongs to exactly one Subscription.
_Avoid_: verification code, activation key, confirmation link (the link only carries the token)

**Confirmation Request**:
The message sent to a Subscriber's Email Address each time they Subscribe, carrying a new Confirmation Token for their Pending Subscription. It is the only thing a Pending Subscription receives. Every Confirmation Request restarts the Confirmation Window, and the tokens from earlier ones keep working.
_Avoid_: welcome email, verification email, invite

**Confirmation Request Limit**:
How many Confirmation Requests a Subscriber can be sent within a rolling period, however many times they Subscribe and whatever Subscriber Name they give. Subscribing past it is refused until enough earlier requests leave the period. It is configurable; the default is 3 an hour.
_Avoid_: rate limit, throttle, quota

### Actions and outcomes

**Subscribe**:
To ask to receive the Newsletter by giving a Subscriber Name and Email Address. Succeeding sends a Confirmation Request for a Pending Subscription: the Subscriber's Current one if it is Pending, or else a new one, for a new Subscriber or for the existing Subscriber with that Email Address.
_Avoid_: register, sign up, create subscription, opt in

**Confirm**:
To prove ownership of the Email Address by presenting the Confirmation Token, moving a Subscription from Pending to Confirmed. Confirming a Subscription that is already Confirmed changes nothing; an Expired Subscription cannot be Confirmed.
_Avoid_: verify, activate, validate

**Unknown Token**:
A Confirmation Token that was never given to any Subscription. Confirming with one is refused.
_Avoid_: invalid token (a malformed token is not even a Confirmation Token), expired token (an Expired Subscription's token is still known)

**Unsubscribe**:
The Subscriber's own choice to end their Subscription.
_Avoid_: cancel, opt out, delete

**Removal**:
An Admin ending a Subscription. The Subscriber did not necessarily ask for it.
_Avoid_: ban, delete, unsubscribe (when an Admin did it)

**Duplicate Subscription**:
An attempt to Subscribe with an Email Address whose Subscriber already has a Confirmed Subscription. It is refused, never merged.
_Avoid_: conflict, already exists

### Access

**Account**:
Someone who can log in to the API. It has an Email Address, a role and an Account Status.
_Avoid_: user, login, member

**Owner**:
The role that manages Admins. There is always at least one Owner.
_Avoid_: superuser, root, administrator

**Admin**:
The role for people who run the Newsletters, and an Account. An Owner can do everything an Admin can, so "Admin" in prose means anyone with Admin permissions, Owners included. An Admin may act on Subscriptions other than their own.
_Avoid_: operator, staff, moderator

**Account Status**:
Where an Account is in its life: **Invited** (an Invite was sent and no password is set yet), **Active** (may log in) or **Removed** (an Owner removed them; may not log in). Only Active Accounts can log in or act.
_Avoid_: state, enabled, disabled, suspended

**Credential**:
How an Account proves who it is. Only the password kind exists now; OAuth is a later kind.
_Avoid_: login, auth

**Invite**:
The Owner's offer to make someone an Admin, delivered by email. It carries an Invite Token.
_Avoid_: signup link, registration

**Invite Token**:
The secret in an Invite. It is used once, expires, is stored hashed and is revoked when superseded.
_Avoid_: activation code, invite link (the link only carries the token)

**Session**:
One login. It lasts as long as its chain of refresh tokens. Logging out ends a Session.
_Avoid_: connection, token

**Actor**:
Who performed an action: an Account, or the CLI.
_Avoid_: user, caller

**Audit Event**:
The application's record that an Actor did something to a resource at a time.
_Avoid_: log entry, audit log

**Change Record**:
The database's record that a row in an audited table was inserted, updated or deleted, whoever did it.
_Avoid_: audit event (that is the application's record), history row

## Relationships

- The **Newsletter** has many **Subscribers**.
- A **Subscriber** has many **Subscriptions** over time, but at most one **Current Subscription**.
- A **Subscription** starts **Pending**. It becomes **Confirmed** if the Subscriber **Confirms** within the **Confirmation Window**, or **Expired** if not. A Confirmed Subscription ends by **Unsubscribe** or **Removal**.
- Once their Subscription has ended or Expired, a **Subscriber** may **Subscribe** again, which creates a new **Subscription**. This holds after a **Removal** too. If they give a different **Subscriber Name**, the new one replaces the old.
- Each **Subscribe** sends one **Confirmation Request**, including while the **Subscription** is still **Pending**, so a Subscriber whose request never reached them can ask again. The **Confirmation Request Limit** caps how often.
- A **Confirmation Token** keeps identifying its **Subscription** after it is **Confirmed** or **Expired**, so presenting it again is never an **Unknown Token**.
- An **Account** has one role, **Owner** or **Admin**, and one **Account Status**. An **Owner** sends an **Invite** to make someone an **Admin**; the **Account** is **Invited** until its **Invite Token** is used with a password, then **Active**.
- Logging in starts a **Session**. Every change made on an **Actor**'s behalf produces an **Audit Event**; the database separately keeps a **Change Record** of each change to an audited row.
- **Unsubscribe** and **Removal** both end a **Subscription**. What tells them apart is who acted: the **Subscriber** or an **Admin**.

## Example dialogue

> **Dev:** "Ursula subscribed yesterday and hasn't clicked the confirmation link. Does she get today's issue?"
> **Domain expert:** "No, her Subscription is still Pending. Only Confirmed Subscriptions receive the Newsletter."
>
> **Dev:** "An Admin took Ursula off the Newsletter. Is that an Unsubscribe?"
> **Domain expert:** "No, that's a Removal. Only Ursula can Unsubscribe."
>
> **Dev:** "Ursula never clicked her link and subscribed again two days later. Duplicate Subscription?"
> **Domain expert:** "No. Her first Subscription Expired after 24 hours, so she has no Current Subscription. She gets a new Pending one, and she's still the same Subscriber."
>
> **Dev:** "Ursula subscribed an hour ago, but the email never arrived, so she subscribed again. Duplicate Subscription?"
> **Domain expert:** "No. It's the same Pending Subscription; she gets another Confirmation Request, and her Confirmation Window starts again from it."
