CREATE INDEX orders_open_exception ON orders (tenant_id)
    WHERE exception IS NOT NULL AND exception_resolved_at IS NULL;

CREATE INDEX refunds_attempt ON refunds (tenant_id, attempt_id);

DROP INDEX orders_customer;
CREATE INDEX orders_customer ON orders (tenant_id, customer_id, placed_at DESC, id DESC)
    WHERE customer_id IS NOT NULL;

DROP INDEX bank_transactions_attempt;
CREATE INDEX bank_transactions_attempt ON bank_transactions (tenant_id, attempt_id)
    INCLUDE (status, amount_minor)
    WHERE attempt_id IS NOT NULL;

DROP INDEX email_messages_list;
CREATE INDEX email_messages_list ON email_messages (tenant_id, id DESC) INCLUDE (to_email);
