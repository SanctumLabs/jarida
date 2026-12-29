-- Dead messages are few among the finished ones, which a large Send adds by the hundred
-- thousand. The outbox figures count them at every scrape, and Admins list them newest first.
CREATE INDEX outbox_messages_dead_idx ON outbox_messages (seq) WHERE status = 'dead';
