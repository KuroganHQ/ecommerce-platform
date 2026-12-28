CREATE TABLE search_console_connections (
    tenant_id     uuid PRIMARY KEY REFERENCES platform.tenants (id),
    property      text NOT NULL CHECK (length(property) BETWEEN 1 AND 500),
    connected_at  timestamptz NOT NULL DEFAULT now(),
    read_from     date,
    read_through  date,
    last_read_at  timestamptz,
    next_read_at  timestamptz NOT NULL DEFAULT now(),
    reading_until timestamptz,
    failures      integer NOT NULL DEFAULT 0,
    problem       text CHECK (problem IN ('not_covered', 'no_access', 'busy', 'unreachable',
                                          'platform_key')),
    problem_at    timestamptz,
    CONSTRAINT search_console_property_of_one_shop UNIQUE (property)
);
CREATE INDEX search_console_connections_due ON search_console_connections (next_read_at);

CREATE TABLE search_console_rows (
    tenant_id   uuid NOT NULL REFERENCES search_console_connections (tenant_id) ON DELETE CASCADE,
    day         date NOT NULL,
    page        text NOT NULL CHECK (octet_length(page) <= 1000),
    query       text NOT NULL CHECK (octet_length(query) <= 500),
    clicks      bigint NOT NULL,
    impressions bigint NOT NULL,
    position    double precision NOT NULL,
    PRIMARY KEY (tenant_id, day, page, query)
);

ALTER TABLE ai_proposals ADD COLUMN searches_from date;

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['search_console_connections', 'search_console_rows']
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

CREATE POLICY due_scan ON search_console_connections FOR SELECT TO app_owner
    USING (next_read_at <= now());
CREATE FUNCTION platform.due_search_console_reads(max_rows integer) RETURNS SETOF uuid
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT c.tenant_id FROM public.search_console_connections c
    JOIN platform.tenants t ON t.id = c.tenant_id AND t.status = 'active'
    WHERE c.next_read_at <= now() AND (c.reading_until IS NULL OR c.reading_until < now())
    ORDER BY c.next_read_at
    LIMIT least(greatest(max_rows, 1), 1000)
$$;

CREATE POLICY retention_read ON search_console_rows FOR SELECT TO app_owner
    USING (day < current_date - 90);
CREATE POLICY retention_purge ON search_console_rows FOR DELETE TO app_owner
    USING (day < current_date - 90);
CREATE POLICY searches_retention_read ON ai_proposals FOR SELECT TO app_owner
    USING (searches_from < current_date - 90 AND status <> 'accepted');
CREATE POLICY searches_retention_purge ON ai_proposals FOR DELETE TO app_owner
    USING (searches_from < current_date - 90 AND status <> 'accepted');
CREATE FUNCTION platform.purge_search_console_rows() RETURNS bigint
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = ''
AS $$
    WITH proposals AS (
        DELETE FROM public.ai_proposals
        WHERE searches_from < current_date - 90 AND status <> 'accepted'
    ), gone AS (
        DELETE FROM public.search_console_rows WHERE day < current_date - 90 RETURNING 1
    )
    SELECT count(*) FROM gone
$$;

REVOKE ALL ON FUNCTION platform.due_search_console_reads(integer),
    platform.purge_search_console_rows() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.due_search_console_reads(integer),
    platform.purge_search_console_rows() TO app_runtime;
