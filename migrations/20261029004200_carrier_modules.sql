SET LOCAL lock_timeout = '5s';

CREATE TABLE enabled_carriers (
    tenant_id  uuid NOT NULL REFERENCES platform.tenants (id),
    carrier    text NOT NULL CHECK (carrier ~ '^[a-z][a-z0-9_]{1,39}$'),
    enabled_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, carrier)
);
COMMENT ON TABLE enabled_carriers IS
    'A row: new orders are offered the shipping methods of this carrier.';

ALTER TABLE carrier_accounts
    DROP CONSTRAINT carrier_accounts_carrier_check,
    ADD CHECK (carrier ~ '^[a-z][a-z0-9_]{1,39}$'),
    ADD COLUMN settings jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(settings) = 'object'),
    ADD COLUMN check_result text CHECK (check_result IN ('passed', 'refused', 'unreachable')),
    ADD COLUMN checked_at timestamptz,
    ADD CHECK ((check_result IS NULL) = (checked_at IS NULL));
ALTER TABLE shipping_methods
    DROP CONSTRAINT shipping_methods_carrier_check,
    ADD CHECK (carrier ~ '^[a-z][a-z0-9_]{1,39}$');
ALTER TABLE shipments
    DROP CONSTRAINT shipments_carrier_check,
    ADD CHECK (carrier ~ '^[a-z][a-z0-9_]{1,39}$');

CREATE POLICY shop211_move ON carrier_accounts TO app_owner USING (true) WITH CHECK (true);
CREATE POLICY shop211_move ON shipping_methods FOR SELECT TO app_owner USING (true);
UPDATE carrier_accounts
SET settings = jsonb_build_object('sender_label', sender_label),
    check_result = 'passed',
    checked_at = updated_at;
-- Checkout offers a method today even when the shop has no account at its carrier.
INSERT INTO enabled_carriers (tenant_id, carrier)
SELECT tenant_id, carrier FROM carrier_accounts
UNION
SELECT tenant_id, CASE WHEN carrier = 'ppl' THEN 'ppl' ELSE 'packeta' END
FROM shipping_methods WHERE carrier <> 'personal_pickup';
DROP POLICY shop211_move ON carrier_accounts;
DROP POLICY shop211_move ON shipping_methods;
ALTER TABLE carrier_accounts DROP COLUMN sender_label;

ALTER TABLE enabled_carriers ENABLE ROW LEVEL SECURITY;
ALTER TABLE enabled_carriers FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON enabled_carriers TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT, DELETE ON enabled_carriers TO app_runtime;
