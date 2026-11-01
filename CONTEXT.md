# Newsletter

Jarida lets people sign up to receive a newsletter by email. This context owns who is signed up and on what terms.

## Language

### People and sign-ups

**Newsletter**:
The publication people sign up to receive. There is exactly one.
_Avoid_: list, mailing list, publication

**Subscriber**:
A person who has signed up to receive the Newsletter, known by their Email Address and Subscriber Name.
_Avoid_: user, member, reader, contact, customer

**Subscription**:
A Subscriber's standing request to receive the Newsletter, which begins the moment they subscribe.
_Avoid_: sign-up, registration, membership

**Subscriber Name**:
The name a Subscriber gives when subscribing, used to address them.
_Avoid_: subscription name, username, display name

**Email Address**:
Where a Subscriber receives the Newsletter. It identifies the Subscriber: no two Subscriptions share one.
_Avoid_: email (on its own), contact, login

### Actions and outcomes

**Subscribe**:
To ask to receive the Newsletter by giving a Subscriber Name and Email Address. Succeeding creates a Subscription.
_Avoid_: register, sign up, create subscription, opt in

**Duplicate Subscription**:
An attempt to subscribe with an Email Address that already has a Subscription. It is refused, never merged.
_Avoid_: conflict, already exists

**Subscribed At**:
The moment a Subscription began.
_Avoid_: created at, join date

## Relationships

- The **Newsletter** has many **Subscribers**.
- A **Subscriber** holds at most one **Subscription** to the **Newsletter**.
- A **Subscription** is identified by its **Email Address**; **Subscribing** with an address that already has one is a **Duplicate Subscription**.

## Example dialogue

> **Dev:** "Ursula subscribed yesterday and is trying again today with the same address. Do we update her Subscriber Name?"
> **Domain expert:** "No. That's a Duplicate Subscription, so it's refused. Her Subscription and its Subscribed At stay as they were."

## Flagged ambiguities

- The code calls the whole record a `Subscription` and its name a `SubscriptionName`. In this language the name belongs to the **Subscriber**, so it is a **Subscriber Name**. Whether **Subscriber** should also become its own entity is still open.
- The stored record has a deletion timestamp, but the language has no word for ending a **Subscription** yet. Is it an **Unsubscribe** (the Subscriber chose to leave) or a removal (we removed them)? Decide before building either.
- Many newsletters first ask the Subscriber to confirm their **Email Address** before sending anything. Whether a **Subscription** starts as pending and is then confirmed is undecided; **Subscribed At** assumes no confirmation step.
