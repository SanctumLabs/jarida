-- Publisher Accounts: their Publisher Profiles, Verification Tokens and the verification request
-- log. See docs/superpowers/specs/2026-11-24-publisher-accounts-design.md.
--
-- No existing row changes: the CHECKs below only widen what accounts may hold.

-- A Publisher is a new Role, and Unverified a new Account Status that only Publishers use.
ALTER TABLE accounts DROP CONSTRAINT accounts_role_check;
ALTER TABLE accounts ADD CONSTRAINT accounts_role_check
    CHECK (role IN ('owner', 'admin', 'publisher'));
ALTER TABLE accounts DROP CONSTRAINT accounts_status_check;
ALTER TABLE accounts ADD CONSTRAINT accounts_status_check
    CHECK (status IN ('unverified', 'invited', 'active', 'removed'));
ALTER TABLE accounts ADD CONSTRAINT accounts_unverified_role_check
    CHECK (status <> 'unverified' OR role = 'publisher');

-- One per Publisher Account. version counts the saves: a save names the version it read, and is
-- refused if another save stored the Profile since.
CREATE TABLE publisher_profiles (
    account_id uuid PRIMARY KEY REFERENCES accounts (id),
    -- The key under the name record_change() reads it by, so Change Records carry it as row_id.
    id uuid GENERATED ALWAYS AS (account_id) STORED,
    display_name text NOT NULL,
    legal_name text NULL,
    organisation text NULL,
    website text NULL,
    description text NULL,
    country text NULL,
    review_status text NOT NULL CHECK (review_status IN
        ('not_submitted', 'awaiting_review', 'verified', 'rejected', 'awaiting_re_review',
         'suspended')),
    -- Where reinstate returns to. Set exactly while Suspended.
    status_before_suspend text NULL CHECK (status_before_suspend IN
        ('verified', 'awaiting_re_review', 'rejected')),
    re_review_pending boolean NOT NULL DEFAULT false,
    review_requested_at timestamptz NULL,
    version bigint NOT NULL DEFAULT 0 CHECK (version >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT publisher_profiles_suspended_check
        CHECK ((review_status = 'suspended') = (status_before_suspend IS NOT NULL)),
    CONSTRAINT publisher_profiles_re_review_pending_check
        CHECK (NOT re_review_pending OR review_status = 'suspended'),
    -- The review queue orders by when review was requested.
    CONSTRAINT publisher_profiles_review_requested_check
        CHECK (review_status NOT IN ('awaiting_review', 'awaiting_re_review')
               OR review_requested_at IS NOT NULL)
);
CREATE INDEX publisher_profiles_review_queue_idx ON publisher_profiles
    (review_status, review_requested_at)
    WHERE review_status IN ('awaiting_review', 'awaiting_re_review');

-- Stored as Invite Tokens are: token_hash is the SHA-256 hex digest of the Verification Token,
-- and the token itself is never stored. A resend replaces the usable tokens of the Account.
CREATE TABLE verification_tokens (
    id uuid PRIMARY KEY,
    token_hash text NOT NULL UNIQUE,
    account_id uuid NOT NULL REFERENCES accounts (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    used_at timestamptz NULL,
    replaced_at timestamptz NULL
);
CREATE INDEX verification_tokens_account_id_idx ON verification_tokens (account_id);

-- The rate-limit log of sign-ups and resends. Counted per Email Address regardless of letter
-- case, over a rolling period that includes its start; each write prunes the address's requests
-- from before the period.
-- Not audited: it is a rate-limit log, as login_attempts is.
CREATE TABLE verification_requests (
    email text NOT NULL,
    requested_at timestamptz NOT NULL
);
CREATE INDEX verification_requests_email_idx ON verification_requests (lower(email), requested_at);

-- Change Records, with the legal name (personal data) and token hashes left out.
CREATE TRIGGER publisher_profiles_changes AFTER INSERT OR UPDATE OR DELETE ON publisher_profiles
    FOR EACH ROW EXECUTE FUNCTION record_change('legal_name');
CREATE TRIGGER verification_tokens_changes AFTER INSERT OR UPDATE OR DELETE ON verification_tokens
    FOR EACH ROW EXECUTE FUNCTION record_change('token_hash');

GRANT SELECT, INSERT, UPDATE ON publisher_profiles, verification_tokens TO jarida_app;
GRANT SELECT, INSERT, DELETE ON verification_requests TO jarida_app;
