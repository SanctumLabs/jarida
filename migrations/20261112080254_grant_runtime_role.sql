-- Grants the runtime role `jarida_app` the privileges the application needs.
-- The role is created by provisioning (scripts/database/postgres/init-db.sh, and the test
-- harness), not by migrations. Every migration that adds a table grants to it explicitly.
GRANT USAGE ON SCHEMA public TO jarida_app;
GRANT SELECT, INSERT, UPDATE ON subscribers, subscriptions TO jarida_app;
GRANT SELECT, INSERT ON subscription_tokens TO jarida_app;
