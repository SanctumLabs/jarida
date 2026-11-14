-- Audit trail: Audit Events (written by the application) and Change Records (written only by
-- the record_change() trigger). See docs/superpowers/specs/2026-11-12-admin-auth-design.md.

CREATE TABLE audit_events (
    id uuid PRIMARY KEY,
    occurred_at timestamptz NOT NULL,
    actor_kind text NOT NULL CHECK (actor_kind IN ('account', 'cli')),
    -- Set when actor_kind = 'account'. The foreign key to accounts(id) is added by the migration
    -- that creates accounts, which does not exist yet.
    actor_account_id uuid NULL,
    actor_detail text NULL,
    action text NOT NULL,
    resource_type text NOT NULL,
    resource_id text NOT NULL,
    details jsonb NOT NULL DEFAULT '{}',
    transaction_id xid8 NOT NULL DEFAULT pg_current_xact_id()
);
CREATE INDEX audit_events_transaction_id_idx ON audit_events (transaction_id);

CREATE TABLE change_records (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    changed_at timestamptz NOT NULL DEFAULT now(),
    table_name text NOT NULL,
    operation text NOT NULL CHECK (operation IN ('INSERT', 'UPDATE', 'DELETE')),
    row_id text NULL,
    old_row jsonb NULL,
    new_row jsonb NULL,
    db_user text NOT NULL,
    application_name text NULL,
    client_addr inet NULL,
    app_actor text NULL,
    transaction_id xid8 NOT NULL DEFAULT pg_current_xact_id()
);
CREATE INDEX change_records_transaction_id_idx ON change_records (transaction_id);

-- Attach per table with the columns to leave out as arguments, e.g. record_change('password_hash').
-- SECURITY DEFINER so the runtime role, which cannot touch change_records, still produces rows.
-- db_user is session_user: inside a SECURITY DEFINER function current_user is the owner.
CREATE FUNCTION record_change() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    excluded text[] := coalesce(TG_ARGV, '{}'); -- TG_ARGV is NULL with no arguments, and jsonb - NULL is NULL
    old_row jsonb;
    new_row jsonb;
BEGIN
    IF TG_OP <> 'INSERT' THEN old_row := to_jsonb(OLD) - excluded; END IF;
    IF TG_OP <> 'DELETE' THEN new_row := to_jsonb(NEW) - excluded; END IF;
    INSERT INTO public.change_records(table_name, operation, row_id, old_row, new_row,
                                      db_user, application_name, client_addr, app_actor)
    VALUES (TG_TABLE_NAME, TG_OP, coalesce(new_row, old_row) ->> 'id', old_row, new_row,
            session_user, current_setting('application_name', true), inet_client_addr(),
            nullif(current_setting('jarida.actor', true), ''));
    RETURN NULL;
END $$;

-- Only the owner may attach it: otherwise the runtime role could attach it to a table of its own
-- (a temp table) and write arbitrary Change Records. EXECUTE is checked only at CREATE TRIGGER.
-- pg_temp is listed last in search_path and relations are schema-qualified, so a temp table
-- named change_records cannot capture the INSERT.
REVOKE EXECUTE ON FUNCTION record_change() FROM PUBLIC;

-- Audit Events are append-only, so any UPDATE or DELETE is tampering.
CREATE TRIGGER audit_events_tampering AFTER UPDATE OR DELETE ON audit_events
    FOR EACH ROW EXECUTE FUNCTION record_change();

-- INSERT is column-level and leaves out transaction_id, so the runtime role cannot set it to
-- another transaction's id and make that transaction's out-of-band changes look matched.
GRANT SELECT ON audit_events TO jarida_app;
GRANT INSERT (id, occurred_at, actor_kind, actor_account_id, actor_detail, action,
              resource_type, resource_id, details) ON audit_events TO jarida_app;
-- Nothing is granted on change_records.
