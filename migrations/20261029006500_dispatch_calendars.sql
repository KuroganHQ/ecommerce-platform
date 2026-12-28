-- When the shop hands parcels over. No row = every Monday to Friday, without a cut-off hour.
CREATE TABLE dispatch_calendars (
    tenant_id   uuid PRIMARY KEY REFERENCES platform.tenants (id),
    weekdays    smallint[] NOT NULL
        CHECK (cardinality(weekdays) > 0 AND weekdays <@ '{1,2,3,4,5,6,7}'::smallint[]),
    cutoff      time,
    closed_days date[] NOT NULL
);
ALTER TABLE dispatch_calendars ENABLE ROW LEVEL SECURITY;
ALTER TABLE dispatch_calendars FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON dispatch_calendars TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT, UPDATE, DELETE ON dispatch_calendars TO app_runtime;
