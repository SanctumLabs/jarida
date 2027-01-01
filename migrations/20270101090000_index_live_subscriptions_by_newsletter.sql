-- Finds the Pending and Confirmed Subscriptions a purged Newsletter still has, which the purge
-- worker closes a chunk at a time. Without it, every chunk, and every later check that none are
-- left, reads through all the Subscriptions the Newsletter ever had.
CREATE INDEX subscriptions_live_by_newsletter_idx
    ON subscriptions (newsletter_id, id) WHERE status IN ('pending', 'confirmed');
