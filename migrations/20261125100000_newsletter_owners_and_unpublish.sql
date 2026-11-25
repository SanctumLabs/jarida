-- Newsletters get an Owner, who is not always their creator, and a new status, Unpublished. See
-- docs/superpowers/specs/2026-11-24-publisher-accounts-design.md.
--
-- The backfill below changes rows of an audited table, so the transaction names its actor.
SELECT set_config('jarida.actor', 'migration:newsletter_owners_and_unpublish', true);

-- The Account that owns the Newsletter. Until now every Newsletter belonged to its creator.
ALTER TABLE newsletters ADD COLUMN owner_id uuid NULL REFERENCES accounts (id);
-- The status a Deleted Newsletter returns to when it is Restored. Set while Deleted, and kept
-- when purged, like deleted_at.
ALTER TABLE newsletters ADD COLUMN status_before_delete text NULL;

-- Existing Newsletters are owned by their creator. A Deleted or purged one returns to Published
-- if it was ever Published (it has a publication stamp), and to Draft if not: the rule the
-- application used before it was stored. Nothing was Unpublished yet.
UPDATE newsletters
SET owner_id = created_by,
    status_before_delete = CASE
        WHEN status NOT IN ('deleted', 'purged') THEN NULL
        WHEN published_at IS NOT NULL THEN 'published'
        ELSE 'draft'
    END;

ALTER TABLE newsletters ALTER COLUMN owner_id SET NOT NULL;
CREATE INDEX newsletters_owner_id_idx ON newsletters (owner_id);

ALTER TABLE newsletters DROP CONSTRAINT newsletters_status_check;
ALTER TABLE newsletters ADD CONSTRAINT newsletters_status_check
    CHECK (status IN ('draft', 'published', 'unpublished', 'deleted', 'purged'));

-- Set exactly while Deleted (and kept once purged). A Newsletter is never deleted from Deleted.
ALTER TABLE newsletters ADD CONSTRAINT newsletters_status_before_delete_check
    CHECK ((status IN ('deleted', 'purged')) = (status_before_delete IS NOT NULL)
       AND (status_before_delete IS NULL
            OR status_before_delete IN ('draft', 'published', 'unpublished')));

-- An Unpublished Newsletter has been Published, and keeps its publication stamp.
ALTER TABLE newsletters ADD CONSTRAINT newsletters_unpublished_status_check
    CHECK (status <> 'unpublished' OR published_at IS NOT NULL);

-- jarida_app already has SELECT, INSERT and UPDATE on newsletters, which covers the new columns.
