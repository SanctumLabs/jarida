-- A Subscription can end: the Subscriber unsubscribes, an Admin removes it, or its Newsletter is
-- Permanently Deleted. The three ending statuses are final, and every ending records when it
-- happened. Expired is computed from the Confirmation Window and is never stored.
--
-- Existing rows are pending or confirmed with no ended_at, so both checks hold for them. No table
-- is added, and jarida_app already has SELECT, INSERT and UPDATE on subscriptions. The existing
-- (subscriber_id, newsletter_id, subscribed_at DESC) index already finds the latest Subscription of
-- a Subscriber to a Newsletter, so no index is added.

ALTER TABLE subscriptions DROP CONSTRAINT subscriptions_status_check;
ALTER TABLE subscriptions ADD CONSTRAINT subscriptions_status_check
    CHECK (status IN ('pending', 'confirmed', 'unsubscribed', 'removed', 'closed'));

ALTER TABLE subscriptions ADD COLUMN ended_at TIMESTAMPTZ NULL;
ALTER TABLE subscriptions ADD CONSTRAINT subscriptions_ended_at_check
    CHECK ((status IN ('unsubscribed', 'removed', 'closed')) = (ended_at IS NOT NULL));
