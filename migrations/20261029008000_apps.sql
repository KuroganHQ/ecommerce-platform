CREATE TABLE platform.apps (
    id                   uuid PRIMARY KEY,
    tenant_id            uuid NOT NULL REFERENCES platform.tenants (id),
    slug                 text NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$'),
    client_secret_digest bytea NOT NULL CHECK (octet_length(client_secret_digest) = 32),
    signing_secret       bytea NOT NULL,
    listed_revision_id   uuid,
    suspended_at         timestamptz,
    suspended_reason     text CHECK (length(suspended_reason) <= 500),
    created_at           timestamptz NOT NULL DEFAULT now(),
    CHECK ((suspended_at IS NULL) = (suspended_reason IS NULL))
);
CREATE INDEX apps_home ON platform.apps (tenant_id);

CREATE TABLE platform.app_revisions (
    id            uuid PRIMARY KEY,
    app_id        uuid NOT NULL REFERENCES platform.apps (id),
    name          text NOT NULL CHECK (length(name) BETWEEN 2 AND 40),
    tagline       text NOT NULL CHECK (length(tagline) BETWEEN 1 AND 90),
    description   text NOT NULL CHECK (length(description) BETWEEN 1 AND 2000),
    category      text NOT NULL CHECK (category IN ('orders', 'products', 'marketing', 'shipping',
                                                    'payments', 'accounting', 'other')),
    icon_asset_id uuid REFERENCES assets (id),
    icon_key      text,
    website       text NOT NULL,
    support_email text NOT NULL,
    privacy_url   text NOT NULL,
    install_url   text NOT NULL,
    webhook_url   text NOT NULL,
    scopes        text[] NOT NULL CHECK (cardinality(scopes) > 0),
    events        text[] NOT NULL,
    state         text NOT NULL DEFAULT 'draft'
                  CHECK (state IN ('draft', 'in_review', 'listed', 'returned')),
    reason        text CHECK (length(reason) <= 500),
    created_by    text NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    submitted_at  timestamptz,
    decided_by    text,
    decided_at    timestamptz,
    UNIQUE (app_id, id),
    CHECK ((icon_asset_id IS NULL) = (icon_key IS NULL)),
    CHECK ((state = 'returned') = (reason IS NOT NULL))
);
CREATE UNIQUE INDEX app_revisions_one_in_review ON platform.app_revisions (app_id)
    WHERE state = 'in_review';
ALTER TABLE platform.apps ADD FOREIGN KEY (id, listed_revision_id)
    REFERENCES platform.app_revisions (app_id, id);

-- What a revision asks for never changes: an installation points at what the shop agreed to.
GRANT SELECT, INSERT,
    UPDATE (client_secret_digest, signing_secret, listed_revision_id, suspended_at, suspended_reason)
    ON platform.apps TO app_runtime;
GRANT SELECT, INSERT, UPDATE (state, reason, submitted_at, decided_by, decided_at)
    ON platform.app_revisions TO app_runtime;

CREATE TABLE app_installations (
    id              uuid PRIMARY KEY,
    tenant_id       uuid NOT NULL REFERENCES platform.tenants (id),
    app_id          uuid NOT NULL REFERENCES platform.apps (id),
    revision_id     uuid NOT NULL,
    code_digest     bytea UNIQUE CHECK (octet_length(code_digest) = 32),
    code_expires_at timestamptz,
    installed_by    text NOT NULL,
    installed_at    timestamptz NOT NULL DEFAULT now(),
    uninstalled_at  timestamptz,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (app_id, revision_id) REFERENCES platform.app_revisions (app_id, id),
    CHECK ((code_digest IS NULL) = (code_expires_at IS NULL)),
    CHECK (uninstalled_at IS NULL OR code_digest IS NULL)
);
CREATE UNIQUE INDEX app_installations_one_active ON app_installations (tenant_id, app_id)
    WHERE uninstalled_at IS NULL;

ALTER TABLE app_installations ENABLE ROW LEVEL SECURITY;
ALTER TABLE app_installations FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON app_installations TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT,
    UPDATE (revision_id, code_digest, code_expires_at, installed_by, installed_at, uninstalled_at)
    ON app_installations TO app_runtime;

ALTER TABLE api_keys
    ADD COLUMN installation_id uuid,
    ADD FOREIGN KEY (tenant_id, installation_id) REFERENCES app_installations (tenant_id, id);
CREATE UNIQUE INDEX api_keys_one_per_installation ON api_keys (installation_id)
    WHERE revoked_at IS NULL;

-- The subscription of an app is signed with the app's secret, not with one of its own.
ALTER TABLE webhook_subscriptions
    ADD COLUMN installation_id uuid,
    ADD FOREIGN KEY (tenant_id, installation_id) REFERENCES app_installations (tenant_id, id),
    ADD UNIQUE (tenant_id, installation_id),
    ALTER COLUMN secret_ciphertext DROP NOT NULL,
    ADD CHECK ((secret_ciphertext IS NULL) = (installation_id IS NOT NULL));

-- Both look-ups run before any tenant context exists.
CREATE POLICY app_lookup ON app_installations FOR SELECT TO app_owner USING (uninstalled_at IS NULL);

CREATE FUNCTION platform.install_code_shop(p_app_id uuid, p_code_digest bytea) RETURNS uuid
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT i.tenant_id
    FROM public.app_installations i
    JOIN platform.tenants t ON t.id = i.tenant_id
    WHERE i.app_id = p_app_id AND i.code_digest = p_code_digest AND i.code_expires_at > now()
      AND i.uninstalled_at IS NULL AND t.status = 'active'
$$;
REVOKE ALL ON FUNCTION platform.install_code_shop(uuid, bytea) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.install_code_shop(uuid, bytea) TO app_runtime;

CREATE OR REPLACE FUNCTION platform.active_api_key(p_digest bytea)
RETURNS TABLE (id uuid, tenant_id uuid, scopes text[], used_lately boolean)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT k.id, k.tenant_id, k.scopes,
           coalesce(k.last_used_at > now() - interval '1 minute', false)
    FROM public.api_keys k
    JOIN platform.tenants t ON t.id = k.tenant_id
    WHERE k.digest = p_digest AND k.revoked_at IS NULL AND t.status = 'active'
      AND (k.installation_id IS NULL OR EXISTS (
          SELECT FROM public.app_installations i
          JOIN platform.apps a ON a.id = i.app_id
          WHERE i.id = k.installation_id AND i.uninstalled_at IS NULL AND a.suspended_at IS NULL))
$$;
