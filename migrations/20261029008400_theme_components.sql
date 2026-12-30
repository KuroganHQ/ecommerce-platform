ALTER TABLE theme_revisions
    DROP CONSTRAINT theme_revisions_change_check,
    ADD CONSTRAINT theme_revisions_change_check
        CHECK (change IN ('default', 'fork', 'tokens', 'upload', 'reset', 'ai', 'preset', 'code',
                          'github', 'components')),
    DROP CONSTRAINT theme_revisions_check1,
    ADD CONSTRAINT theme_revisions_made_from_look_check
        CHECK (made_from_look IS NULL OR change IN ('preset', 'components'));
