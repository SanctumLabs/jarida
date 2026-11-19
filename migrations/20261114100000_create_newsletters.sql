-- Newsletters and their images. See docs/superpowers/specs/2026-11-14-newsletters-design.md,
-- "Data model".

CREATE TABLE newsletters (
    id uuid PRIMARY KEY,
    name text NOT NULL,
    -- NewsletterName::key(), written by the application: the one case-folding rule for names.
    -- Postgres lower() can fold non-ASCII text differently from Rust, so no index uses it.
    name_key text NOT NULL,
    slug text NOT NULL,
    description text NOT NULL,
    created_by uuid NOT NULL REFERENCES accounts (id),
    -- 'purged' is a storage detail: a Deleted Newsletter whose Restore Window was seen to have
    -- passed, so that the unique indexes stop reserving its name and Slug.
    status text NOT NULL CHECK (status IN ('draft', 'published', 'deleted', 'purged')),
    -- Set when Published and kept after that, including while Deleted.
    published_at timestamptz NULL,
    published_by uuid NULL REFERENCES accounts (id),
    -- Set while Deleted, cleared when Restored, and kept when purged.
    deleted_at timestamptz NULL,
    deleted_by uuid NULL REFERENCES accounts (id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    -- A stamp is a time and an Account, or neither.
    CONSTRAINT newsletters_published_stamp_check
        CHECK ((published_at IS NULL) = (published_by IS NULL)),
    CONSTRAINT newsletters_deleted_stamp_check
        CHECK ((deleted_at IS NULL) = (deleted_by IS NULL)),
    -- Deleted and purged Newsletters have a deletion stamp; the others do not.
    CONSTRAINT newsletters_deleted_status_check
        CHECK ((status IN ('deleted', 'purged')) = (deleted_at IS NOT NULL)),
    -- A Published Newsletter has a publication stamp; a Draft has none. A Deleted or purged one
    -- has it if it was ever Published.
    CONSTRAINT newsletters_published_status_check
        CHECK ((status <> 'published' OR published_at IS NOT NULL)
           AND (status <> 'draft' OR published_at IS NULL))
);

CREATE UNIQUE INDEX newsletters_name_key_idx ON newsletters (name_key) WHERE status <> 'purged';
CREATE UNIQUE INDEX newsletters_slug_idx ON newsletters (slug) WHERE status <> 'purged';
-- Public listing: Published Newsletters, most recently published first.
CREATE INDEX newsletters_status_published_at_idx ON newsletters (status, published_at DESC);
CREATE INDEX newsletters_created_by_idx ON newsletters (created_by);
CREATE INDEX newsletters_published_by_idx ON newsletters (published_by);
CREATE INDEX newsletters_deleted_by_idx ON newsletters (deleted_by);

CREATE TABLE newsletter_images (
    id uuid PRIMARY KEY,
    newsletter_id uuid NOT NULL REFERENCES newsletters (id),
    kind text NOT NULL CHECK (kind IN ('icon', 'banner')),
    object_key text NOT NULL UNIQUE,
    status text NOT NULL CHECK (status IN ('pending', 'current', 'replaced')),
    -- Set when the upload is confirmed.
    content_type text NULL CHECK (content_type IN ('image/png', 'image/jpeg', 'image/webp')),
    size_bytes bigint NULL CHECK (size_bytes > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    confirmed_at timestamptz NULL,
    -- Until when a pending upload may be confirmed.
    expires_at timestamptz NOT NULL,
    CONSTRAINT newsletter_images_confirmed_check
        CHECK ((status = 'pending') = (confirmed_at IS NULL)
           AND (confirmed_at IS NULL) = (content_type IS NULL)
           AND (confirmed_at IS NULL) = (size_bytes IS NULL))
);
-- At most one current Icon and one current Banner per Newsletter.
CREATE UNIQUE INDEX newsletter_images_current_idx ON newsletter_images (newsletter_id, kind)
    WHERE status = 'current';
CREATE INDEX newsletter_images_newsletter_id_idx ON newsletter_images (newsletter_id);

CREATE TRIGGER newsletters_changes AFTER INSERT OR UPDATE OR DELETE ON newsletters
    FOR EACH ROW EXECUTE FUNCTION record_change();
CREATE TRIGGER newsletter_images_changes AFTER INSERT OR UPDATE OR DELETE ON newsletter_images
    FOR EACH ROW EXECUTE FUNCTION record_change();

GRANT SELECT, INSERT, UPDATE ON newsletters, newsletter_images TO jarida_app;
