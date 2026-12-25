SET LOCAL lock_timeout = '5s';
ALTER TABLE payment_methods DROP CONSTRAINT payment_methods_kind_check,
    ADD CONSTRAINT payment_methods_kind_check
        CHECK (kind IN ('stripe', 'payu', 'tatrapay', 'bank_transfer', 'cod', 'fake'));
ALTER TABLE carts DROP CONSTRAINT carts_payment_method_check,
    ADD CONSTRAINT carts_payment_method_check
        CHECK (payment_method IN ('stripe', 'payu', 'tatrapay', 'bank_transfer', 'cod', 'fake'));
ALTER TABLE orders DROP CONSTRAINT orders_payment_method_check,
    ADD CONSTRAINT orders_payment_method_check
        CHECK (payment_method IN ('stripe', 'payu', 'tatrapay', 'bank_transfer', 'cod', 'fake'));
ALTER TABLE payment_attempts DROP CONSTRAINT payment_attempts_method_check,
    ADD CONSTRAINT payment_attempts_method_check
        CHECK (method IN ('stripe', 'payu', 'tatrapay', 'bank_transfer', 'cod', 'fake')),
    ADD COLUMN started_from text,
    ADD COLUMN chosen_at timestamptz,
    ADD COLUMN authorized_at timestamptz,
    ADD COLUMN ask_at timestamptz,
    ADD COLUMN asked_at timestamptz;
ALTER TABLE platform.provider_events DROP CONSTRAINT provider_events_provider_check,
    ADD CONSTRAINT provider_events_provider_check
        CHECK (provider IN ('stripe', 'payu', 'tatrapay'));
COMMENT ON COLUMN payment_attempts.started_from IS
    'The checkout origin the customer left for the bank; the only one they are sent back to.';
COMMENT ON COLUMN payment_attempts.chosen_at IS
    'When the bank first said that the customer had chosen how to pay: the link no longer works.';
COMMENT ON COLUMN payment_attempts.authorized_at IS
    'When the bank first said that the money is on its way. The order waits 7 days from then.';
COMMENT ON COLUMN payment_attempts.ask_at IS
    'When the bank is asked about the payment next; null once its answer is final or 8 days passed.';

CREATE UNIQUE INDEX payment_attempts_tatrapay ON payment_attempts (provider_ref)
    WHERE method = 'tatrapay';
CREATE INDEX payment_attempts_ask_at ON payment_attempts (ask_at) WHERE ask_at IS NOT NULL;
CREATE POLICY tatrapay_scan ON payment_attempts FOR SELECT TO app_owner
    USING (method = 'tatrapay' AND provider_ref IS NOT NULL);

CREATE FUNCTION platform.due_tatrapay_questions(max_rows integer)
RETURNS TABLE (tenant_id uuid, attempt_id uuid)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT a.tenant_id, a.id FROM public.payment_attempts a
    WHERE a.method = 'tatrapay' AND a.provider_ref IS NOT NULL AND a.ask_at <= now()
    ORDER BY a.ask_at
    LIMIT least(greatest(max_rows, 1), 1000)
$$;
CREATE FUNCTION platform.tatrapay_payment(payment text)
RETURNS TABLE (tenant_id uuid, attempt_id uuid)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT a.tenant_id, a.id FROM public.payment_attempts a
    WHERE a.method = 'tatrapay' AND a.provider_ref = payment
$$;
REVOKE ALL ON FUNCTION platform.due_tatrapay_questions(integer), platform.tatrapay_payment(text)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.due_tatrapay_questions(integer), platform.tatrapay_payment(text)
    TO app_runtime;
