-- SHOP-174: a run can continue another one of the same shop. NULL in all three: the run is the
-- first of its chain (every older run).
ALTER TABLE ai_theme_runs
    ADD COLUMN continues_run_id uuid,
    -- The first run of the chain.
    ADD COLUMN chain_id uuid,
    -- The version whose source the run starts from; base_revision_id stays the version the chain
    -- began with, which the diff is measured from.
    ADD COLUMN start_revision_id uuid,
    -- Reference pictures of the request: [{id, name}].
    ADD COLUMN pictures jsonb NOT NULL DEFAULT '[]'
        CHECK (jsonb_typeof(pictures) = 'array' AND jsonb_array_length(pictures) <= 3),
    ADD CONSTRAINT ai_theme_runs_follow_up
        CHECK (num_nonnulls(continues_run_id, chain_id, start_revision_id) IN (0, 3)),
    ADD FOREIGN KEY (tenant_id, continues_run_id) REFERENCES ai_theme_runs (tenant_id, id),
    ADD FOREIGN KEY (tenant_id, chain_id) REFERENCES ai_theme_runs (tenant_id, id),
    ADD FOREIGN KEY (tenant_id, start_revision_id) REFERENCES theme_revisions (tenant_id, id);
