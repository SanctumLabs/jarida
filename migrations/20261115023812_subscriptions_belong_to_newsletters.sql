-- Every Subscription is to one Newsletter. See docs/superpowers/specs/2026-11-14-newsletters-design.md,
-- "subscriptions (changed)".

-- No Subscription exists yet, and there is no Newsletter to give one that did, so refuse rather
-- than invent one.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM subscriptions) THEN
        RAISE EXCEPTION 'subscriptions must be empty: there is no Newsletter to give them';
    END IF;
END $$;

ALTER TABLE subscriptions ADD COLUMN newsletter_id uuid NOT NULL REFERENCES newsletters (id);

-- At most one Confirmed Subscription per Subscriber to each Newsletter.
DROP INDEX subscriptions_one_confirmed_per_subscriber_idx;
CREATE UNIQUE INDEX subscriptions_one_confirmed_per_subscriber_idx
    ON subscriptions (subscriber_id, newsletter_id) WHERE status = 'confirmed';

-- Finds a Subscriber's latest Subscription to a Newsletter.
DROP INDEX subscriptions_subscriber_id_subscribed_at_idx;
CREATE INDEX subscriptions_subscriber_id_subscribed_at_idx
    ON subscriptions (subscriber_id, newsletter_id, subscribed_at DESC);

-- Index the foreign key to newsletters, as every other foreign key is.
CREATE INDEX subscriptions_newsletter_id_idx ON subscriptions (newsletter_id);

-- jarida_app already has SELECT, INSERT and UPDATE on subscriptions, and no table is added.
