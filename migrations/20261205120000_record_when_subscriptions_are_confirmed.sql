-- An Issue's Audience is the Subscriptions Confirmed at the moment of Send, so a Subscription
-- records when it was Confirmed. See docs/superpowers/specs/2026-12-05-issues-design.md,
-- "Audience".
--
-- confirmed_at is set once, by Confirm, and kept when the Subscription ends: an Ended
-- Subscription may or may not have been Confirmed, so the check only constrains Pending and
-- Confirmed rows. Existing Confirmed rows are backfilled from updated_at, which Confirm set; a
-- Confirmed row is never updated again until it ends. Ended rows are left NULL, because their
-- updated_at is when they ended.

SELECT set_config('jarida.actor', 'migration:record_when_subscriptions_are_confirmed', true);

ALTER TABLE subscriptions ADD COLUMN confirmed_at TIMESTAMPTZ NULL;

UPDATE subscriptions SET confirmed_at = updated_at WHERE status = 'confirmed';

ALTER TABLE subscriptions ADD CONSTRAINT subscriptions_confirmed_at_check
    CHECK (
        (status <> 'confirmed' OR confirmed_at IS NOT NULL)
        AND (status <> 'pending' OR confirmed_at IS NULL)
    );

-- The fan-out walks a Newsletter's Confirmed Subscriptions in id order (keyset pagination).
CREATE INDEX subscriptions_confirmed_by_newsletter_idx
    ON subscriptions (newsletter_id, id) WHERE status = 'confirmed';

-- jarida_app already has SELECT, INSERT and UPDATE on subscriptions, and no table is added.
