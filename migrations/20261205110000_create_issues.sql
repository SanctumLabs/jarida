-- Newsletter Issues. See docs/superpowers/specs/2026-12-05-issues-design.md.
-- Audited like newsletters: every write is an Actor's, with an Audit Event in its transaction.
-- The fan-out's progress is delivery plumbing and will live in its own, unaudited table.

CREATE TABLE issues (
    id uuid PRIMARY KEY,
    newsletter_id uuid NOT NULL REFERENCES newsletters (id),
    subject text NOT NULL,
    body text NOT NULL,                       -- Markdown, as written
    status text NOT NULL CHECK (status IN ('draft', 'sending', 'sent', 'cancelled')),
    created_at timestamptz NOT NULL,
    created_by uuid NOT NULL REFERENCES accounts (id),
    updated_at timestamptz NOT NULL DEFAULT now(),
    -- 1 when written; every stored change makes the next. A write names the version it read, so
    -- a change the writer did not see is never overwritten.
    version bigint NOT NULL DEFAULT 1 CHECK (version >= 1),
    -- The moment of Send, which decides the Audience, and who Sent it. Set from Sending on.
    sent_at timestamptz NULL,
    sent_by uuid NULL REFERENCES accounts (id),
    cancelled_at timestamptz NULL,
    cancelled_by uuid NULL REFERENCES accounts (id),
    -- Made from the body once, at Send, and never changed after.
    rendered_html text NULL,
    rendered_text text NULL,
    CONSTRAINT issues_sent_stamp_check CHECK ((sent_at IS NULL) = (sent_by IS NULL)),
    CONSTRAINT issues_cancelled_stamp_check CHECK ((cancelled_at IS NULL) = (cancelled_by IS NULL)),
    CONSTRAINT issues_sent_status_check CHECK ((status = 'draft') = (sent_at IS NULL)),
    CONSTRAINT issues_rendition_check
        CHECK ((sent_at IS NULL) = (rendered_html IS NULL)
           AND (rendered_html IS NULL) = (rendered_text IS NULL)),
    CONSTRAINT issues_cancelled_status_check CHECK ((status = 'cancelled') = (cancelled_at IS NOT NULL))
);

-- An Admin's or Publisher's list: a Newsletter's Issues, newest first.
CREATE INDEX issues_newsletter_id_created_at_idx ON issues (newsletter_id, created_at DESC, id DESC);
CREATE INDEX issues_created_by_idx ON issues (created_by);
CREATE INDEX issues_sent_by_idx ON issues (sent_by);
CREATE INDEX issues_cancelled_by_idx ON issues (cancelled_by);

CREATE TRIGGER issues_changes AFTER INSERT OR UPDATE OR DELETE ON issues
    FOR EACH ROW EXECUTE FUNCTION record_change();

-- DELETE: only a Draft is ever deleted, with its issue.deleted Audit Event.
GRANT SELECT, INSERT, UPDATE, DELETE ON issues TO jarida_app;
