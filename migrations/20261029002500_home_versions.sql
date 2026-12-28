SET LOCAL lock_timeout = '5s';

CREATE TABLE home_versions (
    id         uuid NOT NULL DEFAULT platform.uuid_v7(),
    tenant_id  uuid NOT NULL REFERENCES platform.tenants (id),
    number     integer CHECK (number > 0),
    sections   jsonb NOT NULL CHECK (jsonb_typeof(sections) = 'array'),
    created_by text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (id),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, number)
);
COMMENT ON COLUMN home_versions.number IS
    'NULL is the draft; the highest number is the live version.';
CREATE UNIQUE INDEX home_versions_draft ON home_versions (tenant_id) WHERE number IS NULL;

CREATE POLICY shop184_move ON home_settings FOR SELECT TO app_owner USING (true);
INSERT INTO home_versions (tenant_id, number, sections, created_by)
SELECT tenant_id, 1,
       jsonb_build_array(jsonb_build_object('type', 'hero', 'id', 'hero') || hero),
       'system'
FROM home_settings;
DROP TABLE home_settings;

ALTER TABLE home_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE home_versions FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON home_versions TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON home_versions TO app_runtime;
