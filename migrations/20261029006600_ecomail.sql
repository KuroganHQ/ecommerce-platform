-- The shop's connection to one contact list at Ecomail. `credentials` seals the API key and the
-- secret of the callback address (AAD `ecomail:<tenant>`); neither is ever logged.
CREATE TABLE ecomail_accounts (
    tenant_id     uuid PRIMARY KEY REFERENCES platform.tenants (id),
    credentials   bytea NOT NULL,
    key_hint      text NOT NULL CHECK (length(key_hint) <= 8),
    callback_hash bytea NOT NULL CHECK (length(callback_hash) = 32),
    list_id       bigint,
    list_name     text CHECK (length(list_name) <= 200),
    enabled       boolean NOT NULL DEFAULT false,
    epoch         uuid NOT NULL DEFAULT platform.uuid_v7(),
    busy_until    timestamptz,
    wait_until    timestamptz,
    read_status   text CHECK (read_status IN ('unsubscribed', 'bounced', 'complained')),
    read_page     integer NOT NULL DEFAULT 1 CHECK (read_page >= 1),
    read_at       timestamptz,
    worked_at     timestamptz,
    problem       text CHECK (problem IN ('key_refused', 'list_gone', 'unreachable', 'asked_to_wait')),
    problem_at    timestamptz,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    CHECK (NOT enabled OR list_id IS NOT NULL)
);
COMMENT ON COLUMN ecomail_accounts.epoch IS
    'Changes with the key or the list: an answer from before the change is not recorded.';
COMMENT ON COLUMN ecomail_accounts.busy_until IS
    'One exchange at a time; a crashed one ends here.';
COMMENT ON COLUMN ecomail_accounts.wait_until IS
    'No call before this time (Retry-After, or a problem the merchant has to solve).';
COMMENT ON COLUMN ecomail_accounts.read_status IS
    'Where the read of those who left stopped; null when it is complete, last at read_at.';

-- What was settled with the list about one address; starts empty with another key or list.
CREATE TABLE ecomail_contacts (
    tenant_id     uuid NOT NULL REFERENCES ecomail_accounts (tenant_id) ON DELETE CASCADE,
    email         text NOT NULL CHECK (length(email) <= 320),
    settled       text CHECK (settled IN ('in', 'out')),
    look_at       timestamptz,
    tried_at      timestamptz,
    refused       text CHECK (refused IN ('in', 'out')),
    refused_at    timestamptz,
    PRIMARY KEY (tenant_id, email)
);
COMMENT ON COLUMN ecomail_contacts.settled IS
    'The state of the subscription that Ecomail has; null when unknown, as during every write.';
COMMENT ON COLUMN ecomail_contacts.look_at IS
    'A message said that this contact changed; it is read before anything happens.';

-- A list the exchange used before: who left it is read once more, then the row goes.
CREATE TABLE ecomail_old_lists (
    tenant_id   uuid NOT NULL REFERENCES ecomail_accounts (tenant_id) ON DELETE CASCADE,
    id          uuid NOT NULL DEFAULT platform.uuid_v7(),
    credentials bytea NOT NULL,
    list_id     bigint NOT NULL,
    read_status text NOT NULL DEFAULT 'unsubscribed'
                CHECK (read_status IN ('unsubscribed', 'bounced', 'complained')),
    read_page   integer NOT NULL DEFAULT 1 CHECK (read_page >= 1),
    PRIMARY KEY (tenant_id, id)
);

-- Erased people to delete at Ecomail, each with the credentials of the account that has the
-- contact, whatever the shop is connected to now.
CREATE TABLE ecomail_erasures (
    tenant_id   uuid NOT NULL REFERENCES platform.tenants (id),
    id          uuid NOT NULL DEFAULT platform.uuid_v7(),
    email       text NOT NULL CHECK (length(email) <= 320),
    credentials bytea,
    key_hint    text NOT NULL,
    tried_at    timestamptz,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, email, credentials)
);
COMMENT ON COLUMN ecomail_erasures.credentials IS
    'Null when the shop can no longer delete the contact and the merchant has to.';

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['ecomail_accounts', 'ecomail_contacts', 'ecomail_old_lists',
        'ecomail_erasures']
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

CREATE POLICY ecomail_scan ON ecomail_accounts FOR SELECT TO app_owner USING (enabled);
CREATE FUNCTION platform.ecomail_shops() RETURNS SETOF uuid
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT a.tenant_id FROM public.ecomail_accounts a
    JOIN platform.tenants t ON t.id = a.tenant_id AND t.status = 'active'
    WHERE a.enabled AND (a.wait_until IS NULL OR a.wait_until <= now())
$$;
REVOKE ALL ON FUNCTION platform.ecomail_shops() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.ecomail_shops() TO app_runtime;

-- `ecomail_bounce` suppresses marketing only, like `complaint`.
ALTER TABLE email_suppressions DROP CONSTRAINT email_suppressions_reason_check,
    ADD CONSTRAINT email_suppressions_reason_check
        CHECK (reason IN ('bounce', 'complaint', 'manual', 'ecomail_bounce'));
