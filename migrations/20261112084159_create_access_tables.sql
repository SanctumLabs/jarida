-- Accounts, their Password Credentials, Invites, Sessions, Refresh Tokens and login attempts.
-- See docs/superpowers/specs/2026-11-12-admin-auth-design.md, "Data model".

CREATE TABLE accounts (
    id uuid PRIMARY KEY,
    email text NOT NULL,
    role text NOT NULL CHECK (role IN ('owner', 'admin')),
    status text NOT NULL CHECK (status IN ('invited', 'active', 'removed')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
-- Email Addresses match regardless of letter case, so they are unique regardless of it too.
CREATE UNIQUE INDEX accounts_email_key ON accounts (lower(email));

CREATE TABLE credentials (
    id uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES accounts (id),
    kind text NOT NULL CHECK (kind IN ('password')),
    password_hash text NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (kind <> 'password' OR password_hash IS NOT NULL)
);
-- At most one password per Account.
CREATE UNIQUE INDEX credentials_password_key ON credentials (account_id) WHERE kind = 'password';

-- token_hash is the SHA-256 hex digest of the Invite Token; the token itself is never stored.
CREATE TABLE invites (
    id uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES accounts (id),
    token_hash text NOT NULL UNIQUE,
    invited_by uuid NOT NULL REFERENCES accounts (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    used_at timestamptz NULL,
    revoked_at timestamptz NULL
);
CREATE INDEX invites_account_id_idx ON invites (account_id);

-- One login. Its Refresh Tokens share its id, so "is this Session live?" is one row lookup.
CREATE TABLE sessions (
    id uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES accounts (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz NULL
);
CREATE INDEX sessions_account_id_idx ON sessions (account_id);

-- token_hash is the SHA-256 hex digest of the Refresh Token; the token itself is never stored.
CREATE TABLE refresh_tokens (
    id uuid PRIMARY KEY,
    session_id uuid NOT NULL REFERENCES sessions (id),
    account_id uuid NOT NULL REFERENCES accounts (id),
    token_hash text NOT NULL UNIQUE,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    replaced_at timestamptz NULL,
    revoked_at timestamptz NULL
);
CREATE INDEX refresh_tokens_session_id_idx ON refresh_tokens (session_id);

CREATE TABLE login_attempts (
    id uuid PRIMARY KEY,
    email text NOT NULL,
    attempted_at timestamptz NOT NULL,
    succeeded boolean NOT NULL
);
-- The login rate limit counts an Email Address's failures regardless of letter case.
CREATE INDEX login_attempts_email_idx ON login_attempts (lower(email), attempted_at);
-- Old attempts are pruned for every Email Address at once.
CREATE INDEX login_attempts_attempted_at_idx ON login_attempts (attempted_at);

-- audit_events was created before accounts existed, without this foreign key.
ALTER TABLE audit_events
    ADD CONSTRAINT audit_events_actor_account_id_fkey
    FOREIGN KEY (actor_account_id) REFERENCES accounts (id);
CREATE INDEX audit_events_actor_account_id_idx ON audit_events (actor_account_id);

-- Change Records for the audited tables, with their secrets left out.
-- refresh_tokens, sessions and login_attempts are not audited (high churn).
CREATE TRIGGER accounts_changes AFTER INSERT OR UPDATE OR DELETE ON accounts
    FOR EACH ROW EXECUTE FUNCTION record_change();
CREATE TRIGGER credentials_changes AFTER INSERT OR UPDATE OR DELETE ON credentials
    FOR EACH ROW EXECUTE FUNCTION record_change('password_hash');
CREATE TRIGGER invites_changes AFTER INSERT OR UPDATE OR DELETE ON invites
    FOR EACH ROW EXECUTE FUNCTION record_change('token_hash');

GRANT SELECT, INSERT, UPDATE ON accounts, credentials, invites, sessions, refresh_tokens TO jarida_app;
GRANT SELECT, INSERT, DELETE ON login_attempts TO jarida_app;
