SET LOCAL lock_timeout = '5s';

ALTER TABLE home_versions ADD COLUMN page_id uuid;
COMMENT ON COLUMN home_versions.page_id IS
    'The content page whose sections these are; NULL is the home page.';
ALTER TABLE home_versions ADD CONSTRAINT home_versions_page
    FOREIGN KEY (tenant_id, page_id) REFERENCES pages (tenant_id, id) ON DELETE CASCADE;

ALTER TABLE home_versions DROP CONSTRAINT home_versions_tenant_id_number_key;
DROP INDEX home_versions_draft;
ALTER TABLE home_versions ADD CONSTRAINT home_versions_number
    UNIQUE NULLS NOT DISTINCT (tenant_id, page_id, number);
COMMENT ON CONSTRAINT home_versions_number ON home_versions IS
    'Also: one draft a page, because the draft has no number.';

ALTER TABLE home_versions ADD COLUMN made_from jsonb;
COMMENT ON COLUMN home_versions.made_from IS
    'Of a draft: the live version, and the status and date of its page, when it was begun or its author last agreed to replace a newer one.';
CREATE POLICY shop295_backfill ON home_versions TO app_owner USING (true) WITH CHECK (true);
UPDATE home_versions draft
SET made_from = jsonb_build_object('live', (
        SELECT live.id FROM home_versions live
        WHERE live.tenant_id = draft.tenant_id AND live.number IS NOT NULL
          AND live.updated_at <= draft.updated_at
        ORDER BY live.number DESC LIMIT 1), 'draft', NULL)
WHERE draft.number IS NULL;
DROP POLICY shop295_backfill ON home_versions;
