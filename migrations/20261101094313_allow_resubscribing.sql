-- A Subscriber may Subscribe again once their Subscription is Expired (or, later, ended), so a
-- Subscriber has many Subscriptions over time.
ALTER TABLE subscriptions DROP CONSTRAINT subscriptions_subscriber_id_key;

-- Finds a Subscriber's latest Subscription.
CREATE INDEX subscriptions_subscriber_id_subscribed_at_idx ON subscriptions(subscriber_id, subscribed_at DESC);

-- At most one Confirmed Subscription per Subscriber. Pending rows cannot be constrained the same
-- way: Expiry is time-based and leaves the status 'pending', so an Expired Subscription stays
-- pending next to the Subscriber's new one. The service refuses a Duplicate Subscription.
CREATE UNIQUE INDEX subscriptions_one_confirmed_per_subscriber_idx ON subscriptions(subscriber_id) WHERE status = 'confirmed';
