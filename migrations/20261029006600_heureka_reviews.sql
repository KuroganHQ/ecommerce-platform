CREATE TABLE heureka_accounts (
    tenant_id      uuid NOT NULL REFERENCES platform.tenants (id),
    country        text NOT NULL CHECK (country IN ('cz', 'sk')),
    market_id      uuid NOT NULL,
    key_ciphertext bytea NOT NULL,
    enabled        boolean NOT NULL,
    updated_at     timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, country),
    CONSTRAINT heureka_accounts_market UNIQUE (tenant_id, market_id),
    FOREIGN KEY (tenant_id, market_id) REFERENCES markets (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE heureka_orders (
    tenant_id  uuid NOT NULL,
    order_id   uuid NOT NULL,
    country    text NOT NULL CHECK (country IN ('cz', 'sk')),
    status     text NOT NULL CHECK (status IN ('waiting', 'refused', 'objected', 'switched_off',
                                               'sending', 'sent', 'wrong_key', 'rejected', 'unclear')),
    item_ids   text[] NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, order_id),
    FOREIGN KEY (tenant_id, order_id) REFERENCES orders (tenant_id, id) ON DELETE CASCADE
);

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['heureka_accounts', 'heureka_orders']
    LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format(
            'CREATE POLICY tenant_isolation ON %I TO app_runtime
                 USING (tenant_id = current_setting(''app.tenant_id'')::uuid)
                 WITH CHECK (tenant_id = current_setting(''app.tenant_id'')::uuid)', t);
        EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON %I TO app_runtime', t);
    END LOOP;
END
$$;
