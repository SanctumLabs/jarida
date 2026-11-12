-- Removing an Account or resetting its password revokes its Refresh Tokens by account_id, and
-- the table only grows (one row per refresh), so look them up by index rather than scanning.
CREATE INDEX refresh_tokens_account_id_idx ON refresh_tokens (account_id);
-- Index the other foreign key to accounts, as every other one is.
CREATE INDEX invites_invited_by_idx ON invites (invited_by);
