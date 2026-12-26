DROP INDEX orders_customer;
CREATE INDEX orders_customer ON orders (tenant_id, customer_id, placed_at DESC, id DESC)
    WHERE customer_id IS NOT NULL;
CREATE INDEX orders_open_exception ON orders (tenant_id)
    WHERE exception IS NOT NULL AND exception_resolved_at IS NULL;
