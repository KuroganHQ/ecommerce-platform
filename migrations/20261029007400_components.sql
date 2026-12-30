SET LOCAL lock_timeout = '5s';

ALTER TABLE platform.theme_artifacts ADD COLUMN components jsonb;
COMMENT ON COLUMN platform.theme_artifacts.components IS
    'The sections the theme brings itself and their settings, from the manifest; NULL for a theme without any.';
