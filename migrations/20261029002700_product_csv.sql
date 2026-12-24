-- SHOP-183: products as one more kind of the CSV import.
ALTER TABLE data_imports
    DROP CONSTRAINT data_imports_kind_check,
    ADD CONSTRAINT data_imports_kind_check
        CHECK (kind IN ('customers', 'orders', 'subscribers', 'products'));

ALTER TABLE import_mappings
    DROP CONSTRAINT import_mappings_source_check,
    ADD CONSTRAINT import_mappings_source_check
        CHECK (source IN ('heureka', 'google', 'store', 'csv'));
