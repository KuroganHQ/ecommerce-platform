SET LOCAL lock_timeout = '5s';

ALTER TABLE order_edits
    ADD COLUMN status text NOT NULL DEFAULT 'applied'
        CHECK (status IN ('waiting', 'applied', 'expired', 'cancelled')),
    ADD COLUMN expires_at timestamptz,
    ADD COLUMN paid_attempt_id uuid,
    ADD CONSTRAINT order_edits_paid_attempt_fk FOREIGN KEY (tenant_id, paid_attempt_id)
        REFERENCES payment_attempts (tenant_id, id),
    ADD CONSTRAINT order_edits_waiting_ends CHECK (status <> 'waiting' OR expires_at IS NOT NULL);
CREATE UNIQUE INDEX order_edits_one_waiting ON order_edits (tenant_id, order_id)
    WHERE status = 'waiting';
CREATE INDEX order_edits_expiry ON order_edits (expires_at) WHERE status = 'waiting';

GRANT UPDATE (status, taxed_on, paid_attempt_id) ON order_edits TO app_runtime;
CREATE POLICY ended_is_final ON order_edits AS RESTRICTIVE FOR UPDATE TO app_runtime
    USING (status = 'waiting') WITH CHECK (true);

ALTER TABLE payment_attempts
    ADD COLUMN edit_id uuid,
    ADD CONSTRAINT payment_attempts_edit_fk FOREIGN KEY (tenant_id, edit_id)
        REFERENCES order_edits (tenant_id, id);
DROP INDEX payment_attempts_variable_symbol;
CREATE UNIQUE INDEX payment_attempts_variable_symbol
    ON payment_attempts (tenant_id, bank_account_id, variable_symbol)
    WHERE variable_symbol IS NOT NULL AND edit_id IS NULL;

ALTER TABLE refunds
    ADD COLUMN part_of uuid,
    ADD CONSTRAINT refunds_part_of_fk FOREIGN KEY (tenant_id, part_of)
        REFERENCES refunds (tenant_id, id);

CREATE POLICY expiry_scan ON order_edits FOR SELECT TO app_owner USING (status = 'waiting');
CREATE FUNCTION platform.due_order_edit_expiries(max_rows integer)
RETURNS TABLE (tenant_id uuid, order_id uuid)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT e.tenant_id, e.order_id FROM public.order_edits e
    WHERE e.status = 'waiting' AND e.expires_at < now()
    ORDER BY e.expires_at
    LIMIT least(greatest(max_rows, 1), 1000)
$$;
REVOKE ALL ON FUNCTION platform.due_order_edit_expiries(integer) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.due_order_edit_expiries(integer) TO app_runtime;
