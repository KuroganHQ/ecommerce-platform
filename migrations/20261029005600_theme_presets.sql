-- SHOP-260: a version made by choosing another preset of the shop's theme.
ALTER TABLE theme_revisions
    DROP CONSTRAINT theme_revisions_change_check,
    ADD CONSTRAINT theme_revisions_change_check
        CHECK (change IN ('default', 'fork', 'tokens', 'upload', 'reset', 'ai', 'preset')),
    -- The key of the preset that was chosen.
    ADD COLUMN preset text CHECK (preset IS NULL OR change = 'preset'),
    -- What of the shop's own changes this version does not show:
    -- {"edits": [prompt of an AI edit], "look": ["colors.buy"]}. NULL: nothing.
    ADD COLUMN left_out jsonb CHECK (jsonb_typeof(left_out) = 'object');
