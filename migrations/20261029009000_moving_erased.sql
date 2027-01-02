-- A person erased here must not come back with a later run of the same old shop. Each old shop keeps
-- a hash of the erased addresses under a key of its own, and nothing else about them.
ALTER TABLE move_sources
    ADD COLUMN erased_key bytea NOT NULL
        DEFAULT uuid_send(gen_random_uuid()) || uuid_send(gen_random_uuid())
        CHECK (length(erased_key) = 32),
    ADD COLUMN erased bytea[] NOT NULL DEFAULT '{}';
