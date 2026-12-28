SET LOCAL lock_timeout = '5s';

ALTER TABLE staff_members
    ADD COLUMN order_email boolean,
    ADD COLUMN stock_email boolean;

ALTER TABLE email_settings
    ADD COLUMN low_stock_limit integer CHECK (low_stock_limit BETWEEN 1 AND 1000000);

CREATE TABLE stock_alerts (
    tenant_id  uuid NOT NULL REFERENCES platform.tenants (id),
    variant_id uuid NOT NULL,
    sold_out   boolean NOT NULL,
    PRIMARY KEY (tenant_id, variant_id),
    FOREIGN KEY (tenant_id, variant_id) REFERENCES variants (tenant_id, id) ON DELETE CASCADE
);
ALTER TABLE stock_alerts ENABLE ROW LEVEL SECURITY;
ALTER TABLE stock_alerts FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON stock_alerts TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON stock_alerts TO app_runtime;
