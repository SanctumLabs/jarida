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
The name a Subscriber gives when subscribing, used to address them.
_Avoid_: subscription name, username, display name

**Email Address**:
Where a Subscriber receives the Newsletter. It identifies the Subscriber: no two Subscribers share one.
_Avoid_: email (on its own), contact, login

**Admin**:
A person who runs the Newsletter and may act on Subscriptions other than their own.
_Avoid_: operator, staff, moderator

### Subscriptions

**Subscription**:
A Subscriber's standing request to receive the Newsletter. It is always in exactly one Subscription Status.
_Avoid_: sign-up, registration, membership

**Subscription Status**:
Where a Subscription is in its life: **Pending** or **Confirmed**.
_Avoid_: state, stage

**Pending**:
A Subscription whose Email Address has not been confirmed yet. Nothing is sent to a Pending Subscription except the confirmation request.
_Avoid_: unconfirmed, inactive, new

**Confirmed**:
A Subscription whose Subscriber has proved they own the Email Address. Only Confirmed Subscriptions receive the Newsletter.
_Avoid_: active, verified, enabled

**Subscribed At**:
The moment a Subscription was requested, when it became Pending.
_Avoid_: created at, join date

### Actions and outcomes

**Subscribe**:
To ask to receive the Newsletter by giving a Subscriber Name and Email Address. Succeeding creates a Pending Subscription.
_Avoid_: register, sign up, create subscription, opt in

**Confirm**:
To prove ownership of the Email Address, moving a Subscription from Pending to Confirmed.
_Avoid_: verify, activate, validate

**Unsubscribe**:
The Subscriber's own choice to end their Subscription.
_Avoid_: cancel, opt out, delete

**Removal**:
An Admin ending a Subscription. The Subscriber did not necessarily ask for it.
_Avoid_: ban, delete, unsubscribe (when an Admin did it)

**Duplicate Subscription**:
An attempt to subscribe with an Email Address that already belongs to a Subscriber. It is refused, never merged.
_Avoid_: conflict, already exists

## Relationships

- The **Newsletter** has many **Subscribers**.
- A **Subscriber** holds at most one **Subscription**.
- A **Subscription** starts **Pending**, becomes **Confirmed** when the Subscriber **Confirms**, and ends by **Unsubscribe** or **Removal**.
- **Unsubscribe** and **Removal** both end a **Subscription**. What tells them apart is who acted: the **Subscriber** or an **Admin**.

## Example dialogue

> **Dev:** "Ursula subscribed yesterday and hasn't clicked the confirmation link. Does she get today's issue?"
> **Domain expert:** "No, her Subscription is still Pending. Only Confirmed Subscriptions receive the Newsletter."
>
> **Dev:** "An Admin took Ursula off the Newsletter. Is that an Unsubscribe?"
> **Domain expert:** "No, that's a Removal. Only Ursula can Unsubscribe."

## Flagged ambiguities

- After an **Unsubscribe** or **Removal**, can the same **Subscriber** **Subscribe** again, and does that make a new **Subscription** or resume the old one? Is a **Removed** Subscriber allowed back at all?
- Does a **Pending** **Subscription** expire if it is never **Confirmed**?
