SET LOCAL lock_timeout = '5s';

ALTER TABLE flow_restore_tokens
    ALTER COLUMN cart_id DROP NOT NULL,
    ADD COLUMN order_id uuid,
    ADD COLUMN market_id uuid,
    ADD CONSTRAINT flow_restore_tokens_source_check
        CHECK (num_nonnulls(cart_id, order_id) = 1 AND (order_id IS NULL) = (market_id IS NULL)),
    ADD FOREIGN KEY (tenant_id, order_id) REFERENCES orders (tenant_id, id) ON DELETE CASCADE,
    ADD FOREIGN KEY (tenant_id, market_id) REFERENCES markets (tenant_id, id) ON DELETE CASCADE;
CREATE INDEX flow_restore_tokens_order_idx ON flow_restore_tokens (tenant_id, order_id)
    WHERE order_id IS NOT NULL;

ALTER TABLE link_grants
    DROP CONSTRAINT link_grants_scope_check;
ALTER TABLE link_grants
    ADD CONSTRAINT link_grants_scope_check
        CHECK (scope IN ('order_read', 'withdrawal_request', 'withdrawal', 'review',
                         'newsletter_confirmation', 'newsletter_preferences',
                         'watch_confirmation', 'watch_unsubscribe', 'flow_unsubscribe',
                         'restore_cart', 'order_again'));
