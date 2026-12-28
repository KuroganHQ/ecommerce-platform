-- The shop's connections to contact lists at Ecomail, one at a time: a connection is one key and
-- one list and neither changes. `credentials` seals the API key and the secret of the callback
-- address (AAD `ecomail:<tenant>`); neither is ever logged, and an ended connection has none.
CREATE TABLE ecomail_connections (
    tenant_id     uuid NOT NULL REFERENCES platform.tenants (id),
    id            uuid NOT NULL DEFAULT platform.uuid_v7(),
    credentials   bytea,
    key_hint      text NOT NULL CHECK (length(key_hint) <= 8),
    callback_hash bytea CHECK (length(callback_hash) = 32),
    list_id       bigint,
    list_name     text CHECK (length(list_name) <= 200),
    enabled       boolean NOT NULL DEFAULT false,
    created_at    timestamptz NOT NULL DEFAULT now(),
    started_at    timestamptz,
    end_by        timestamptz,
    ended_at      timestamptz,
    busy_until    timestamptz,
    wait_until    timestamptz,
    read_status   text CHECK (read_status IN ('unsubscribed', 'bounced', 'complained')),
    read_page     integer NOT NULL DEFAULT 1 CHECK (read_page >= 1),
    read_at       timestamptz,
    worked_at     timestamptz,
    problem       text CHECK (problem IN ('key_refused', 'list_gone', 'unreachable', 'asked_to_wait')),
    problem_at    timestamptz,
    PRIMARY KEY (tenant_id, id),
    CHECK (NOT enabled OR (list_id IS NOT NULL AND started_at IS NOT NULL AND end_by IS NULL)),
    CHECK ((ended_at IS NULL) = (credentials IS NOT NULL)),
    CHECK ((ended_at IS NULL) = (callback_hash IS NOT NULL)),
    CHECK (ended_at IS NULL OR NOT enabled)
);
CREATE UNIQUE INDEX ecomail_connections_live ON ecomail_connections (tenant_id)
    WHERE ended_at IS NULL;
COMMENT ON COLUMN ecomail_connections.started_at IS
    'First switched on; before that nobody was sent.';
COMMENT ON COLUMN ecomail_connections.end_by IS
    'The merchant ended the connection: only the last exchange runs, and it is given up at this time when Ecomail does not answer.';
COMMENT ON COLUMN ecomail_connections.busy_until IS
    'One exchange at a time; a crashed one ends here.';
COMMENT ON COLUMN ecomail_connections.wait_until IS
    'No call before this time (Retry-After, or a problem the merchant has to solve).';
COMMENT ON COLUMN ecomail_connections.read_status IS
    'Where the read of those who left stopped; null when it is complete, last at read_at.';

-- What was settled with the list of the live connection about one subscriber.
CREATE TABLE ecomail_contacts (
    tenant_id     uuid NOT NULL,
    subscriber_id uuid NOT NULL,
    settled       text CHECK (settled IN ('in', 'out')),
    look_at       timestamptz,
    tried_at      timestamptz,
    refused       text CHECK (refused IN ('in', 'out')),
    refused_at    timestamptz,
    PRIMARY KEY (tenant_id, subscriber_id),
    FOREIGN KEY (tenant_id, subscriber_id) REFERENCES subscribers (tenant_id, id) ON DELETE CASCADE
);
COMMENT ON COLUMN ecomail_contacts.settled IS
    'The state of the subscription that Ecomail has; null when unknown, as during every write.';
COMMENT ON COLUMN ecomail_contacts.look_at IS
    'A message said that this contact changed; it is read before anything happens.';

-- People to remove at Ecomail: erased ones from the whole account, by the worker or by hand, and
-- ones who left the shop from the list, only by hand.
CREATE TABLE ecomail_removals (
    tenant_id     uuid NOT NULL,
    id            uuid NOT NULL DEFAULT platform.uuid_v7(),
    connection_id uuid NOT NULL,
    email         text NOT NULL CHECK (length(email) <= 320),
    what          text NOT NULL DEFAULT 'delete' CHECK (what IN ('delete', 'unsubscribe')),
    by_hand       boolean NOT NULL DEFAULT false,
    tried_at      timestamptz,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, connection_id, email),
    CHECK (by_hand OR what = 'delete'),
    FOREIGN KEY (tenant_id, connection_id) REFERENCES ecomail_connections (tenant_id, id)
);

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['ecomail_connections', 'ecomail_contacts', 'ecomail_removals']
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

CREATE POLICY ecomail_scan ON ecomail_connections FOR SELECT TO app_owner USING (ended_at IS NULL);
CREATE FUNCTION platform.ecomail_shops() RETURNS SETOF uuid
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT a.tenant_id FROM public.ecomail_connections a
    JOIN platform.tenants t ON t.id = a.tenant_id AND t.status = 'active'
    WHERE a.ended_at IS NULL AND (a.enabled OR a.end_by IS NOT NULL)
      AND (a.wait_until IS NULL OR a.wait_until <= now() OR a.end_by <= now())
$$;
REVOKE ALL ON FUNCTION platform.ecomail_shops() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.ecomail_shops() TO app_runtime;

-- `ecomail_bounce` suppresses marketing only, like `complaint`.
ALTER TABLE email_suppressions DROP CONSTRAINT email_suppressions_reason_check,
    ADD CONSTRAINT email_suppressions_reason_check
        CHECK (reason IN ('bounce', 'complaint', 'manual', 'ecomail_bounce'));
