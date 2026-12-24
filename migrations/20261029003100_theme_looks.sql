SET LOCAL lock_timeout = '5s';

CREATE TABLE theme_looks (
    id          uuid NOT NULL DEFAULT platform.uuid_v7(),
    tenant_id   uuid NOT NULL REFERENCES platform.tenants (id),
    number      integer NOT NULL CHECK (number > 0),
    revision_id uuid NOT NULL,
    tokens      jsonb NOT NULL CHECK (jsonb_typeof(tokens) = 'object'),
    created_by  text NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (id),
    UNIQUE (tenant_id, number),
    FOREIGN KEY (tenant_id, revision_id) REFERENCES theme_revisions (tenant_id, id)
);
COMMENT ON TABLE theme_looks IS
    'Colours, fonts and corners of a theme revision. The highest number of a revision counts; without a row its artifact''s tokens do.';

ALTER TABLE theme_looks ENABLE ROW LEVEL SECURITY;
ALTER TABLE theme_looks FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON theme_looks TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT ON theme_looks TO app_runtime;
