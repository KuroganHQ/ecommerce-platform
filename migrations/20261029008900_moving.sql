-- Moving a whole shop here (SHOP-309): the old shop as a durable source, one run at a time, what was
-- staged, which of our entities came from where, and pictures fetched on their own.

-- An event of a move must not reach webhooks, flows, mail or paid AI jobs. The writer names itself in
-- `app.event_origin`, which ends with its transaction like `app.tenant_id`.
ALTER TABLE queue.outbox ADD COLUMN origin text CHECK (length(origin) <= 32);

CREATE OR REPLACE FUNCTION queue.publish(p_type text, p_payload jsonb) RETURNS bigint
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = ''
AS $$
    INSERT INTO queue.outbox (tenant_id, type, payload, origin)
    VALUES (nullif(current_setting('app.tenant_id', true), '')::uuid, p_type, p_payload,
            nullif(current_setting('app.event_origin', true), ''))
    RETURNING id
$$;

-- An old shop: two shops of one platform never mix their ids.
CREATE TABLE move_sources (
    id         uuid NOT NULL,
    tenant_id  uuid NOT NULL REFERENCES platform.tenants (id),
    platform   text NOT NULL CHECK (platform ~ '^[a-z]{1,32}$'),
    -- Host and path without `www.` and a trailing slash: `example.cz`, `example.com/shop`.
    address    text NOT NULL CHECK (length(address) BETWEEN 3 AND 500),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (id),
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, platform, address)
);

CREATE TABLE shop_moves (
    id            uuid NOT NULL,
    tenant_id     uuid NOT NULL REFERENCES platform.tenants (id),
    source_id     uuid NOT NULL,
    market_id     uuid NOT NULL,
    way           text NOT NULL CHECK (way IN ('connection', 'files')),
    status        text NOT NULL DEFAULT 'collecting'
                  CHECK (status IN ('collecting', 'reading', 'ready', 'writing', 'done', 'failed',
                                    'cancelled')),
    -- What a failed run goes on with.
    failed_step   text CHECK (failed_step IN ('reading', 'writing')),
    parts         jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(parts) = 'array'),
    files         jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(files) = 'object'),
    -- Keys and private links, sealed; `access_names` says which ones are there.
    access        bytea,
    access_names  text[] NOT NULL DEFAULT '{}',
    -- Every step ends by raising `turn`: a job of an older turn does nothing.
    turn          integer NOT NULL DEFAULT 0,
    position      jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(position) = 'object'),
    report        jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(report) = 'object'),
    result        jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(result) = 'object'),
    waiting_until timestamptz,
    error         text CHECK (length(error) <= 64),
    error_detail  text CHECK (length(error_detail) <= 500),
    created_by    text NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    -- When reading began: the clock of its sales and dates, the same for every turn.
    read_at       timestamptz,
    finished_at   timestamptz,
    PRIMARY KEY (id),
    UNIQUE (tenant_id, id),
    CHECK ((status = 'failed') = (failed_step IS NOT NULL)),
    FOREIGN KEY (tenant_id, source_id) REFERENCES move_sources (tenant_id, id),
    FOREIGN KEY (tenant_id, market_id) REFERENCES markets (tenant_id, id)
);
CREATE UNIQUE INDEX shop_moves_one_open ON shop_moves (tenant_id)
    WHERE status NOT IN ('done', 'cancelled');
CREATE INDEX shop_moves_recent ON shop_moves (tenant_id, id DESC);

-- Records as they were read, in the private bucket. A row exists only for an object that was written.
CREATE TABLE move_chunks (
    tenant_id  uuid NOT NULL REFERENCES platform.tenants (id),
    move_id    uuid NOT NULL,
    number     integer NOT NULL,
    part       text NOT NULL,
    object_key text NOT NULL CHECK (length(object_key) <= 300),
    records    integer NOT NULL CHECK (records >= 0),
    PRIMARY KEY (tenant_id, move_id, number),
    FOREIGN KEY (tenant_id, move_id) REFERENCES shop_moves (tenant_id, id) ON DELETE CASCADE
);

CREATE TABLE move_mappings (
    tenant_id   uuid NOT NULL REFERENCES platform.tenants (id),
    source_id   uuid NOT NULL,
    kind        text NOT NULL CHECK (kind ~ '^[a-z_]{1,32}$'),
    -- The old id; a digest where the old id is an e-mail address.
    external_id text NOT NULL CHECK (length(external_id) BETWEEN 1 AND 2000),
    -- No FK: an entity deleted here stays deleted, and its row says so. NULL: left out on purpose.
    entity_id   uuid,
    -- What the move last wrote: `{"prices": {"<list>": 29000}, "stock": 6}`.
    wrote       jsonb NOT NULL DEFAULT '{}',
    -- The last run that met it in the old shop.
    seen_in     uuid,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, source_id, kind, external_id),
    FOREIGN KEY (tenant_id, source_id) REFERENCES move_sources (tenant_id, id)
);
CREATE INDEX move_mappings_entity ON move_mappings (tenant_id, kind, entity_id);

-- A picture of an entity that a move wrote: `gallery` joins the product, `cover` is the picture of a
-- category or page, `text` stands in a description.
CREATE TABLE move_pictures (
    id         uuid NOT NULL,
    tenant_id  uuid NOT NULL REFERENCES platform.tenants (id),
    move_id    uuid NOT NULL,
    kind       text NOT NULL CHECK (kind IN ('product', 'category', 'page')),
    entity_id  uuid NOT NULL,
    place      text NOT NULL CHECK (place IN ('gallery', 'cover', 'text')),
    position   integer NOT NULL DEFAULT 0,
    url        text NOT NULL CHECK (length(url) BETWEEN 1 AND 2000),
    alt        text CHECK (length(alt) <= 300),
    locale     text,
    variant_id uuid,
    asset_id   uuid,
    status     text NOT NULL DEFAULT 'waiting'
               CHECK (status IN ('waiting', 'processing', 'done', 'failed')),
    error      text CHECK (length(error) <= 300),
    PRIMARY KEY (id),
    UNIQUE (tenant_id, kind, entity_id, place, url),
    FOREIGN KEY (tenant_id, move_id) REFERENCES shop_moves (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX move_pictures_open ON move_pictures (tenant_id, move_id, status);

-- Shipping, payment, discount, refunds, both addresses and the number the customer knows.
ALTER TABLE archived_orders ADD COLUMN details jsonb CHECK (jsonb_typeof(details) = 'object');

-- Pictures of a move are remembered per address, like those of the other imports.
ALTER TABLE import_mappings
    DROP CONSTRAINT import_mappings_source_check,
    ADD CONSTRAINT import_mappings_source_check
        CHECK (source IN ('heureka', 'google', 'store', 'csv', 'move'));

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['move_sources', 'shop_moves', 'move_chunks', 'move_mappings',
                             'move_pictures']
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
