ALTER TABLE import_mappings
    DROP CONSTRAINT import_mappings_source_check,
    ADD CONSTRAINT import_mappings_source_check
        CHECK (source IN ('heureka', 'google', 'store', 'csv'));
