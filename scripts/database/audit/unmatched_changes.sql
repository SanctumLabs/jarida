-- Change Records with no Audit Event in the same transaction: changes made outside the
-- application (psql, a script) or tampering. Migrations that change audited rows are exempt
-- because they set jarida.actor to 'migration:<name>'.
-- Run as the owner role: `make db.audit.unmatched`.
SELECT c.* FROM change_records c
WHERE NOT EXISTS (SELECT 1 FROM audit_events a WHERE a.transaction_id = c.transaction_id)
  AND coalesce(c.app_actor, '') NOT LIKE 'migration:%'
ORDER BY c.id;
