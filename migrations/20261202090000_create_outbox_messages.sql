-- The transactional outbox: every email the application owes is recorded here, in the same
-- transaction as the change that caused it, and delivered by the relay afterwards.
-- See docs/superpowers/specs/2026-11-30-outbox-design.md.
--
-- Deliberately unaudited: no record_change() trigger. It is delivery plumbing, its rows reference
-- audited rows, and each owed email already follows an Audit Event of the change that caused it.

CREATE TABLE outbox_messages (
    id uuid PRIMARY KEY,                         -- also the Idempotency-Key, and the token derivation input
    seq bigint GENERATED ALWAYS AS IDENTITY,     -- recording order; decides which review email is newer
    kind text NOT NULL,
    payload jsonb NOT NULL,                      -- kind-specific, encoded by the adapter
    payload_version smallint NOT NULL,
    subject_id uuid NOT NULL,                    -- the Subscription, Invite or Account it is about; for ops queries
    priority smallint NOT NULL,                  -- lower is sooner: 0 transactional, 10 bulk
    status text NOT NULL DEFAULT 'pending',
    attempts integer NOT NULL DEFAULT 0,         -- incremented at claim, so a crash mid-send still counts
    available_at timestamptz NOT NULL DEFAULT now(),
    claim_id uuid NULL,                          -- fencing token of the current claim
    locked_until timestamptz NULL,               -- lease expiry of the current claim
    last_error text NULL,                        -- the latest failed attempt; never a response body, an address or a token
    outcome_reason text NULL,                    -- why the row ended discarded or dead; set once, with the status
    created_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz NULL,
    CONSTRAINT outbox_messages_kind_check CHECK (kind IN (
        'confirmation_request', 'admin_invite', 'publisher_verification',
        'publisher_already_registered', 'publisher_verified', 'publisher_rejected',
        'publisher_suspended', 'publisher_reinstated')),
    CONSTRAINT outbox_messages_status_check CHECK (status IN ('pending', 'delivered', 'discarded', 'dead'))
);

CREATE INDEX outbox_messages_due_idx ON outbox_messages (priority, available_at) WHERE status = 'pending';
CREATE INDEX outbox_messages_subject_id_idx ON outbox_messages (subject_id, kind, seq);
-- Finished rows are deleted once their retention passes, because their payloads hold addresses.
CREATE INDEX outbox_messages_finished_idx ON outbox_messages (completed_at) WHERE status <> 'pending';

GRANT SELECT, INSERT, UPDATE, DELETE ON outbox_messages TO jarida_app;
