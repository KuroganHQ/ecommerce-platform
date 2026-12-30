CREATE TABLE theme_github_connections (
    tenant_id       uuid PRIMARY KEY REFERENCES platform.tenants (id),
    id              uuid NOT NULL,
    installation_id bigint NOT NULL,
    repository_id   bigint NOT NULL,
    repository      text NOT NULL CHECK (length(repository) BETWEEN 3 AND 200),
    branch          text NOT NULL CHECK (length(branch) BETWEEN 1 AND 200),
    connected_at    timestamptz NOT NULL DEFAULT now(),
    asked_at        timestamptz NOT NULL DEFAULT now(),
    checked_at      timestamptz,
    synced_commit   text,
    proposed        text,
    owed            uuid,
    owed_refusal    text,
    left_out        integer NOT NULL DEFAULT 0,
    problem         text CHECK (problem IN ('no_access', 'no_branch', 'bad_files', 'waiting', 'busy',
                                            'unreachable', 'platform_key', 'protected_branch',
                                            'refused')),
    problem_details jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(problem_details) = 'array')
);
CREATE INDEX theme_github_connections_push
    ON theme_github_connections (repository_id, installation_id);

CREATE TABLE theme_github_attempts (
    tenant_id     uuid NOT NULL REFERENCES platform.tenants (id),
    staff_id      text NOT NULL,
    state_hash    bytea,
    code_verifier text,
    repositories  jsonb CHECK (jsonb_typeof(repositories) = 'array'),
    expires_at    timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, staff_id)
);

CREATE TABLE theme_github_commits (
    tenant_id     uuid NOT NULL REFERENCES platform.tenants (id),
    connection_id uuid NOT NULL,
    sha           text NOT NULL,
    revision_id   uuid NOT NULL,
    url           text NOT NULL,
    author        text,
    message       text NOT NULL,
    pull_request  text,
    made_at       timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (tenant_id, connection_id, sha),
    FOREIGN KEY (tenant_id, revision_id) REFERENCES theme_revisions (tenant_id, id)
);
CREATE INDEX theme_github_commits_of_revision ON theme_github_commits (tenant_id, revision_id);

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['theme_github_connections', 'theme_github_attempts',
                             'theme_github_commits']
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

CREATE POLICY push_lookup ON theme_github_connections FOR SELECT TO app_owner USING (true);
CREATE FUNCTION platform.theme_github_shops(installation bigint, repository bigint, branch text)
RETURNS SETOF uuid
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT c.tenant_id FROM public.theme_github_connections c
    JOIN platform.tenants t ON t.id = c.tenant_id AND t.status = 'active'
    WHERE c.repository_id = $2 AND c.installation_id = $1 AND c.branch = $3
$$;
REVOKE ALL ON FUNCTION platform.theme_github_shops(bigint, bigint, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.theme_github_shops(bigint, bigint, text) TO app_runtime;

ALTER TABLE theme_revisions
    DROP CONSTRAINT theme_revisions_change_check,
    ADD CONSTRAINT theme_revisions_change_check
        CHECK (change IN ('default', 'fork', 'tokens', 'upload', 'reset', 'ai', 'preset',
                          'code', 'github'));
