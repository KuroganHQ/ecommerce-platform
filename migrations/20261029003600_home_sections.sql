SET LOCAL lock_timeout = '5s';

ALTER TABLE home_versions ADD COLUMN own_sections boolean NOT NULL DEFAULT false;
COMMENT ON COLUMN home_versions.own_sections IS
    'False: the standard sections follow the hero. True: exactly what `sections` lists.';

ALTER TABLE platform.theme_artifacts ADD COLUMN sections text[];
COMMENT ON COLUMN platform.theme_artifacts.sections IS
    'Home page section types the theme renders; NULL for a theme that builds its own home page.';
