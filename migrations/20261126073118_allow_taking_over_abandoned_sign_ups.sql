-- An Owner's Invite may take over an abandoned Publisher sign-up: an Unverified Account with no
-- live Verification Token becomes an Invited Admin, and its Publisher Profile is deleted in the
-- same transaction. See docs/superpowers/specs/2026-11-24-publisher-accounts-design.md.
--
-- No existing row changes: this only lets the runtime role delete a Profile.
GRANT DELETE ON publisher_profiles TO jarida_app;
