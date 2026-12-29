-- The Issue an Issue Email belongs to, read from its payload, so Admins can re-drive one Issue's
-- Dead messages and the deliveries of an Issue can be counted. Generated, so existing rows get it
-- and nothing that records a message has to know. Adding a stored column rewrites the table
-- under an exclusive lock: apply it while no large Send is queued.
ALTER TABLE outbox_messages ADD COLUMN issue_id uuid NULL
    GENERATED ALWAYS AS (
        CASE WHEN kind = 'newsletter_issue' THEN (payload ->> 'issue_id')::uuid END
    ) STORED;
CREATE INDEX outbox_messages_issue_id_idx ON outbox_messages (issue_id, status)
    WHERE issue_id IS NOT NULL;
