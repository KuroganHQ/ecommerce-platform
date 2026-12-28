-- A size guide is a page of the shop; products and categories point at it.
ALTER TABLE products
    ADD COLUMN size_guide_id uuid,
    ADD FOREIGN KEY (tenant_id, size_guide_id) REFERENCES pages (tenant_id, id)
        ON DELETE SET NULL (size_guide_id);
ALTER TABLE categories
    ADD COLUMN size_guide_id uuid,
    ADD FOREIGN KEY (tenant_id, size_guide_id) REFERENCES pages (tenant_id, id)
        ON DELETE SET NULL (size_guide_id);
CREATE INDEX products_size_guide ON products (tenant_id, size_guide_id) WHERE size_guide_id IS NOT NULL;
CREATE INDEX categories_size_guide ON categories (tenant_id, size_guide_id) WHERE size_guide_id IS NOT NULL;
