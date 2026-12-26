SET LOCAL lock_timeout = '5s';

CREATE TABLE saved_views (
    id         uuid NOT NULL DEFAULT platform.uuid_v7() PRIMARY KEY,
    tenant_id  uuid NOT NULL REFERENCES platform.tenants (id),
    user_id    text NOT NULL,
    list       text NOT NULL CHECK (list ~ '^[a-z][a-z0-9_]{0,39}$'),
    name       text NOT NULL CHECK (length(name) BETWEEN 1 AND 60),
    query      text NOT NULL CHECK (length(query) BETWEEN 1 AND 4000),
    UNIQUE (tenant_id, user_id, list, name),
    FOREIGN KEY (tenant_id, user_id) REFERENCES staff_members (tenant_id, user_id) ON DELETE CASCADE
);
COMMENT ON TABLE saved_views IS
    'Filters a staff member keeps as a tab of an admin list: `query` is the address without `q`.';

ALTER TABLE saved_views ENABLE ROW LEVEL SECURITY;
ALTER TABLE saved_views FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON saved_views TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON saved_views TO app_runtime;
