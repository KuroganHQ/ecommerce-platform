ALTER TABLE data_imports
    DROP CONSTRAINT data_imports_kind_check,
    ADD CONSTRAINT data_imports_kind_check
        CHECK (kind IN ('customers', 'orders', 'subscribers', 'products'));
