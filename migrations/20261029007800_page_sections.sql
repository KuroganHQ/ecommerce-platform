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
