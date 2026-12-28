SET LOCAL lock_timeout = '5s';

CREATE TABLE order_edits (
    id         uuid NOT NULL,
    tenant_id  uuid NOT NULL,
    order_id   uuid NOT NULL,
    before     jsonb NOT NULL,
    after      jsonb NOT NULL,
    actor      text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (id),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, order_id) REFERENCES orders (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX order_edits_order ON order_edits (tenant_id, order_id, created_at);

ALTER TABLE order_edits ENABLE ROW LEVEL SECURITY;
ALTER TABLE order_edits FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON order_edits TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT ON order_edits TO app_runtime;

GRANT DELETE ON order_lines TO app_runtime;
