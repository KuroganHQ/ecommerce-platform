CREATE TABLE api_keys (
    id           uuid PRIMARY KEY,
    tenant_id    uuid NOT NULL REFERENCES platform.tenants (id),
    name         text NOT NULL CHECK (length(name) BETWEEN 1 AND 80),
    scopes       text[] NOT NULL CHECK (cardinality(scopes) > 0),
    digest       bytea NOT NULL UNIQUE CHECK (octet_length(digest) = 32),
    hint         text NOT NULL,
    created_by   text NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz,
    revoked_at   timestamptz,
    UNIQUE (tenant_id, id)
);

ALTER TABLE api_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE api_keys FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON api_keys TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT, UPDATE (last_used_at, revoked_at) ON api_keys TO app_runtime;

-- Runs before any tenant context exists: the key decides the tenant.
CREATE POLICY key_lookup ON api_keys FOR SELECT TO app_owner USING (revoked_at IS NULL);
CREATE FUNCTION platform.active_api_key(p_digest bytea)
RETURNS TABLE (id uuid, tenant_id uuid, scopes text[], used_lately boolean)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT k.id, k.tenant_id, k.scopes,
           coalesce(k.last_used_at > now() - interval '1 minute', false)
    FROM public.api_keys k
    JOIN platform.tenants t ON t.id = k.tenant_id
    WHERE k.digest = p_digest AND k.revoked_at IS NULL AND t.status = 'active'
$$;
REVOKE ALL ON FUNCTION platform.active_api_key(bytea) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.active_api_key(bytea) TO app_runtime;
