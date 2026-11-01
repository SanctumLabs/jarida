-- A Subscriber is its own entity, and a Subscription has a status (pending until confirmed).
-- Ending a Subscription will be an explicit Unsubscribe or Removal, so the soft-delete column goes.
CREATE TABLE subscribers(
    id uuid NOT NULL, PRIMARY KEY (id),
    name TEXT NOT NULL,
    email TEXT NOT NULL UNIQUE,
    created_at timestamptz NOT NULL default now(),
    updated_at timestamptz NOT NULL default now()
);

-- Existing rows keep their id as the Subscriber's id.
INSERT INTO subscribers(id, name, email, created_at, updated_at)
SELECT id, name, email, created_at, updated_at FROM subscriptions;

ALTER TABLE subscriptions ADD COLUMN subscriber_id uuid NULL REFERENCES subscribers(id);
UPDATE subscriptions SET subscriber_id = id;
ALTER TABLE subscriptions ALTER COLUMN subscriber_id SET NOT NULL;
ALTER TABLE subscriptions ADD CONSTRAINT subscriptions_subscriber_id_key UNIQUE (subscriber_id);

-- Nobody has confirmed an Email Address yet, so every existing Subscription is pending.
ALTER TABLE subscriptions ADD COLUMN status TEXT NOT NULL DEFAULT 'pending';
ALTER TABLE subscriptions ALTER COLUMN status DROP DEFAULT;
ALTER TABLE subscriptions ADD CONSTRAINT subscriptions_status_check CHECK (status IN ('pending', 'confirmed'));

ALTER TABLE subscriptions DROP COLUMN email;
ALTER TABLE subscriptions DROP COLUMN name;
ALTER TABLE subscriptions DROP COLUMN deleted_at;
