-- SHOP-260: a version made by choosing another preset of the shop's theme.
ALTER TABLE theme_revisions
    DROP CONSTRAINT theme_revisions_change_check,
    ADD CONSTRAINT theme_revisions_change_check
        CHECK (change IN ('default', 'fork', 'tokens', 'upload', 'reset', 'ai', 'preset')),
    -- The key of the preset that was chosen.
    ADD COLUMN preset text CHECK (preset IS NULL OR change = 'preset'),
    -- The number of the saved look (theme_looks) it was made from. NULL: the live theme had none.
    ADD COLUMN made_from_look integer CHECK (made_from_look IS NULL OR change = 'preset'),
    -- What of the shop's own changes this version does not show:
    -- {"edits": [prompt of an AI edit], "look": ["colors.buy"]}. NULL: nothing.
    ADD COLUMN left_out jsonb CHECK (jsonb_typeof(left_out) = 'object');
