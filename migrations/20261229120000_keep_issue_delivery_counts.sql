-- How many of an Issue's emails ended each way, for the rows retention has deleted from
-- outbox_messages. Retention adds to these in the statement that deletes, so these plus the rows
-- left always count every Issue Email once. Issue Emails deleted before this migration are in
-- neither: for those Issues the counts add up to less than audience_count.
ALTER TABLE issue_fanouts
    ADD COLUMN forgotten_delivered bigint NOT NULL DEFAULT 0 CHECK (forgotten_delivered >= 0),
    ADD COLUMN forgotten_discarded bigint NOT NULL DEFAULT 0 CHECK (forgotten_discarded >= 0),
    ADD COLUMN forgotten_dead bigint NOT NULL DEFAULT 0 CHECK (forgotten_dead >= 0);
