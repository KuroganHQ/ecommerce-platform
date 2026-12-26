DROP INDEX bank_transactions_attempt;
CREATE INDEX bank_transactions_attempt ON bank_transactions (tenant_id, attempt_id)
    INCLUDE (status, amount_minor)
    WHERE attempt_id IS NOT NULL;
