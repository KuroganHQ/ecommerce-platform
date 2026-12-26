SET LOCAL lock_timeout = '5s';
ALTER TABLE payment_methods DROP CONSTRAINT payment_methods_kind_check,
    ADD CONSTRAINT payment_methods_kind_check
        CHECK (kind IN ('stripe', 'payu', 'tatrapay', 'paypal', 'besteron', 'gopay',
                        'bank_transfer', 'cod', 'fake'));
ALTER TABLE carts DROP CONSTRAINT carts_payment_method_check,
    ADD CONSTRAINT carts_payment_method_check
        CHECK (payment_method IN ('stripe', 'payu', 'tatrapay', 'paypal', 'besteron', 'gopay',
                                  'bank_transfer', 'cod', 'fake'));
ALTER TABLE orders DROP CONSTRAINT orders_payment_method_check,
    ADD CONSTRAINT orders_payment_method_check
        CHECK (payment_method IN ('stripe', 'payu', 'tatrapay', 'paypal', 'besteron', 'gopay',
                                  'bank_transfer', 'cod', 'fake'));
ALTER TABLE payment_attempts DROP CONSTRAINT payment_attempts_method_check,
    ADD CONSTRAINT payment_attempts_method_check
        CHECK (method IN ('stripe', 'payu', 'tatrapay', 'paypal', 'besteron', 'gopay',
                          'bank_transfer', 'cod', 'fake'));
ALTER TABLE platform.provider_events DROP CONSTRAINT provider_events_provider_check,
    ADD CONSTRAINT provider_events_provider_check
        CHECK (provider IN ('stripe', 'payu', 'tatrapay', 'besteron', 'gopay'));

CREATE UNIQUE INDEX payment_attempts_gopay ON payment_attempts (provider_ref)
    WHERE method = 'gopay';
CREATE POLICY gopay_scan ON payment_attempts FOR SELECT TO app_owner
    USING (method = 'gopay' AND provider_ref IS NOT NULL);

CREATE FUNCTION platform.gopay_payment(payment text)
RETURNS TABLE (tenant_id uuid, attempt_id uuid)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT a.tenant_id, a.id FROM public.payment_attempts a
    WHERE a.method = 'gopay' AND a.provider_ref = payment
$$;
REVOKE ALL ON FUNCTION platform.gopay_payment(text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.gopay_payment(text) TO app_runtime;

ALTER TABLE refunds ADD COLUMN sent_at timestamptz;
COMMENT ON COLUMN refunds.sent_at IS
    'When we last sent the refund to GoPay, which takes no number of ours and pays a repeat twice, or first saw one made at a provider.';
