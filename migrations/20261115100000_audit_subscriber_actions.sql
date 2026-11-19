-- Subscribers' own actions (Subscribe, Confirm) are audited like the Admins' and the CLI's:
-- the Audit Event names the Subscriber, and the subscription tables record Change Records.

ALTER TABLE audit_events DROP CONSTRAINT audit_events_actor_kind_check;
ALTER TABLE audit_events ADD CONSTRAINT audit_events_actor_kind_check
    CHECK (actor_kind IN ('account', 'cli', 'subscriber'));

-- Set when actor_kind = 'subscriber'. The Audit Event is recorded before the writes it describes,
-- and a new Subscriber's row is one of them, so the key is checked when the transaction commits.
ALTER TABLE audit_events ADD COLUMN actor_subscriber_id uuid NULL;
ALTER TABLE audit_events ADD CONSTRAINT audit_events_actor_subscriber_id_fkey
    FOREIGN KEY (actor_subscriber_id) REFERENCES subscribers (id)
    DEFERRABLE INITIALLY DEFERRED;
CREATE INDEX audit_events_actor_subscriber_id_idx ON audit_events (actor_subscriber_id);

GRANT INSERT (actor_subscriber_id) ON audit_events TO jarida_app;

-- Names and email addresses are personal data, so a Subscriber's Change Records leave them out.
CREATE TRIGGER subscriptions_changes AFTER INSERT OR UPDATE OR DELETE ON subscriptions
    FOR EACH ROW EXECUTE FUNCTION record_change();
CREATE TRIGGER subscribers_changes AFTER INSERT OR UPDATE OR DELETE ON subscribers
    FOR EACH ROW EXECUTE FUNCTION record_change('name', 'email');
