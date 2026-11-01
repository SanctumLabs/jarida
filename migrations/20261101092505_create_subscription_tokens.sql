-- A Confirmation Token lets a Subscriber Confirm the Subscription it was given to.
-- Tokens are kept after Confirming, so presenting one again is a no-op rather than unknown.
CREATE TABLE subscription_tokens(
    token TEXT NOT NULL, PRIMARY KEY (token),
    subscription_id uuid NOT NULL REFERENCES subscriptions(id),
    created_at timestamptz NOT NULL default now()
);

CREATE INDEX subscription_tokens_subscription_id_idx ON subscription_tokens(subscription_id);
