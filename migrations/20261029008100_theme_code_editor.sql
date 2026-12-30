-- The code editor (SHOP-297): versions made from changed files, with a note about the change.
ALTER TABLE theme_revisions
    DROP CONSTRAINT theme_revisions_change_check,
    ADD CONSTRAINT theme_revisions_change_check
        CHECK (change IN ('default', 'fork', 'tokens', 'upload', 'reset', 'ai', 'preset', 'code')),
    ADD COLUMN note text CHECK (char_length(note) BETWEEN 1 AND 200);
