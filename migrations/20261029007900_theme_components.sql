-- SHOP-296: a version made by adding the ready-made components a shop's own theme lacks.
-- `code` (SHOP-297) and `github` (SHOP-298) are listed so that the order of the merges does not matter.
ALTER TABLE theme_revisions
    DROP CONSTRAINT theme_revisions_change_check,
    ADD CONSTRAINT theme_revisions_change_check
        CHECK (change IN ('default', 'fork', 'tokens', 'upload', 'reset', 'ai', 'preset', 'code',
                          'github', 'components'));
