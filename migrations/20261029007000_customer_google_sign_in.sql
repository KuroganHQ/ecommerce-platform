CREATE TABLE customer_identities (
    tenant_id    uuid NOT NULL,
    issuer       text NOT NULL,
    subject      text NOT NULL CHECK (length(subject) BETWEEN 1 AND 255),
    customer_id  uuid NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz,
    PRIMARY KEY (tenant_id, issuer, subject),
    UNIQUE (tenant_id, customer_id, issuer),
    FOREIGN KEY (tenant_id, customer_id) REFERENCES customers (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE customer_google_attempts (
    tenant_id       uuid NOT NULL REFERENCES platform.tenants (id),
    state_hash      bytea NOT NULL CHECK (length(state_hash) = 32),
    browser_hash    bytea NOT NULL CHECK (length(browser_hash) = 32),
    market_id       uuid NOT NULL,
    account_origin  text NOT NULL,
    redirect        text NOT NULL CHECK (redirect ~ '^/' AND redirect !~ '^/[/\\]'
                                         AND redirect !~ '[[:space:][:cntrl:]\\]'
                                         AND length(redirect) <= 500),
    nonce           text NOT NULL,
    code_verifier   text NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    expires_at      timestamptz NOT NULL,
    returned_at     timestamptz,
    code_hash       bytea CHECK (length(code_hash) = 32),
    code_expires_at timestamptz,
    issuer          text,
    subject         text,
    email           text CHECK (length(email) <= 254),
    PRIMARY KEY (tenant_id, state_hash),
    FOREIGN KEY (tenant_id, market_id) REFERENCES markets (tenant_id, id),
    CHECK (code_hash IS NULL OR (code_expires_at IS NOT NULL AND issuer IS NOT NULL
                                 AND subject IS NOT NULL AND returned_at IS NOT NULL))
);
CREATE INDEX customer_google_attempts_browser ON customer_google_attempts (tenant_id, browser_hash);
CREATE INDEX customer_google_attempts_expiry ON customer_google_attempts (expires_at);

ALTER TABLE customer_magic_links
    ADD COLUMN google_issuer  text,
    ADD COLUMN google_subject text,
    ADD COLUMN browser_hash   bytea CHECK (length(browser_hash) = 32),
    ADD CONSTRAINT customer_magic_links_google
        CHECK (num_nonnulls(google_issuer, google_subject, browser_hash) IN (0, 3));

ALTER TABLE customer_auth_attempts
    DROP CONSTRAINT customer_auth_attempts_kind_check,
    ADD CONSTRAINT customer_auth_attempts_kind_check
        CHECK (kind IN ('magic_link', 'login_failed', 'newsletter', 'review', 'google_start'));

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['customer_identities', 'customer_google_attempts'] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format(
            'CREATE POLICY tenant_isolation ON %I TO app_runtime
                 USING (tenant_id = current_setting(''app.tenant_id'')::uuid)
                 WITH CHECK (tenant_id = current_setting(''app.tenant_id'')::uuid)', t);
        EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON %I TO app_runtime', t);
    END LOOP;
END $$;

CREATE POLICY retention_read ON customer_google_attempts FOR SELECT TO app_owner USING (true);
CREATE POLICY retention_purge ON customer_google_attempts FOR DELETE TO app_owner
    USING (expires_at < now() - interval '1 day');

CREATE OR REPLACE FUNCTION platform.purge_customer_auth() RETURNS bigint
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = ''
AS $$
    WITH sessions AS (
        DELETE FROM public.customer_sessions WHERE expires_at < now() RETURNING 1
    ), links AS (
        DELETE FROM public.customer_magic_links WHERE expires_at < now() - interval '1 day'
        RETURNING 1
    ), attempts AS (
        DELETE FROM public.customer_auth_attempts WHERE at < now() - interval '1 day' RETURNING 1
    ), salts AS (
        DELETE FROM platform.ip_salts WHERE day < (now() AT TIME ZONE 'utc')::date - 1 RETURNING 1
    ), codes AS (
        DELETE FROM public.account_codes WHERE expires_at < now() RETURNING 1
    ), google AS (
        DELETE FROM public.customer_google_attempts WHERE expires_at < now() - interval '1 day'
        RETURNING 1
    )
    SELECT (SELECT count(*) FROM sessions) + (SELECT count(*) FROM links)
         + (SELECT count(*) FROM attempts) + (SELECT count(*) FROM salts)
         + (SELECT count(*) FROM codes) + (SELECT count(*) FROM google)
$$;
