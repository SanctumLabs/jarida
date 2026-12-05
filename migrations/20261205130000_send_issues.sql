-- Send: an Issue moves to Sending, a fan-out worker records one Issue Email per Confirmed
-- Subscription in chunks, and the Issue becomes Sent. See
-- docs/superpowers/specs/2026-12-05-issues-design.md, "Send and fan-out".
--
-- No existing row changes: every Issue is a Draft (no postal_address needed) and the outbox has
-- no newsletter_issue rows, so every new check holds for them.

-- The Postal Address printed in every Issue Email's footer, frozen at Send like the rendition.
ALTER TABLE issues ADD COLUMN postal_address text NULL;
ALTER TABLE issues ADD CONSTRAINT issues_postal_address_check
    CHECK ((sent_at IS NULL) = (postal_address IS NULL));

-- The fan-out Cancels an Issue whose Newsletter stopped being Published while it was Sending,
-- with no Account acting: cancelled_by stays NULL.
ALTER TABLE issues DROP CONSTRAINT issues_cancelled_stamp_check;
ALTER TABLE issues ADD CONSTRAINT issues_cancelled_stamp_check
    CHECK (cancelled_by IS NULL OR cancelled_at IS NOT NULL);

-- The fan-out worker finishes a Send with no Account acting, so its Audit Event names the
-- process instead (actor_detail).
ALTER TABLE audit_events DROP CONSTRAINT audit_events_actor_kind_check;
ALTER TABLE audit_events ADD CONSTRAINT audit_events_actor_kind_check
    CHECK (actor_kind IN ('account', 'cli', 'subscriber', 'system'));

-- One row per Sent Issue: the fan-out's progress, kept apart from the audited issues table
-- because a worker's cursor updates are delivery plumbing with no Actor. Deliberately unaudited.
CREATE TABLE issue_fanouts (
    issue_id uuid PRIMARY KEY REFERENCES issues (id),
    newsletter_id uuid NOT NULL REFERENCES newsletters (id),
    -- The moment of Send: the Audience is the Subscriptions Confirmed at or before it.
    sent_at timestamptz NOT NULL,
    -- The last Subscription id recorded; the next chunk starts after it.
    cursor_id uuid NULL,
    -- Issue Emails recorded so far. A replayed chunk inserts nothing, so it is never counted twice.
    audience_count bigint NOT NULL DEFAULT 0 CHECK (audience_count >= 0),
    claim_id uuid NULL,              -- fencing token of the current claim
    locked_until timestamptz NULL,   -- lease expiry of the current claim
    finished_at timestamptz NULL,    -- every Issue Email recorded, or the Issue stopped
    created_at timestamptz NOT NULL DEFAULT now()
);
-- Finds unfinished fan-outs to claim.
CREATE INDEX issue_fanouts_unfinished_idx ON issue_fanouts (created_at) WHERE finished_at IS NULL;
CREATE INDEX issue_fanouts_newsletter_id_idx ON issue_fanouts (newsletter_id);

GRANT SELECT, INSERT, UPDATE ON issue_fanouts TO jarida_app;

-- Issue Emails in the outbox. dedupe_key ('issue:<issue>:<subscription>') makes a replayed
-- fan-out chunk insert nothing.
ALTER TABLE outbox_messages DROP CONSTRAINT outbox_messages_kind_check;
ALTER TABLE outbox_messages ADD CONSTRAINT outbox_messages_kind_check CHECK (kind IN (
    'confirmation_request', 'admin_invite', 'publisher_verification',
    'publisher_already_registered', 'publisher_verified', 'publisher_rejected',
    'publisher_suspended', 'publisher_reinstated', 'newsletter_issue'));
ALTER TABLE outbox_messages ADD COLUMN dedupe_key text NULL;
CREATE UNIQUE INDEX outbox_messages_dedupe_key_idx
    ON outbox_messages (dedupe_key) WHERE dedupe_key IS NOT NULL;
