-- SHOP-191: an AI version is checked in two parts. `fast` runs every gate but Lighthouse,
-- `fast_passed` waits for the agent to finish, `full` runs Lighthouse on the same artifact.
-- NULL: not an AI version, or older than this column.
ALTER TABLE theme_revisions
    ADD COLUMN check_stage text,
    ADD CONSTRAINT theme_revisions_check_stage
        CHECK (check_stage IS NULL
               OR (change = 'ai' AND check_stage IN ('fast', 'fast_passed', 'full'))),
    ADD CONSTRAINT theme_revisions_fully_checked
        CHECK (status NOT IN ('ready', 'published', 'superseded')
               OR check_stage IS NULL OR check_stage = 'full');
