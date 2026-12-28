SET LOCAL lock_timeout = '5s';

ALTER TABLE carrier_accounts
    ADD COLUMN hook_id text CHECK (hook_id ~ '^[A-Za-z0-9]{1,64}$'),
    ADD COLUMN hook_hash bytea CHECK (octet_length(hook_hash) = 32),
    ADD CONSTRAINT carrier_accounts_hook_check CHECK ((hook_id IS NULL) = (hook_hash IS NULL));
COMMENT ON COLUMN carrier_accounts.hook_id IS
    'The ID PayPal gave to the address its messages for this shop go to.';
COMMENT ON COLUMN carrier_accounts.hook_hash IS
    'SHA-256 of the random part of that address. The part itself is known to PayPal only.';

ALTER TABLE payment_methods DROP CONSTRAINT payment_methods_kind_check,
    ADD CONSTRAINT payment_methods_kind_check CHECK
        (kind IN ('stripe', 'payu', 'tatrapay', 'paypal', 'bank_transfer', 'cod', 'fake'));
ALTER TABLE carts DROP CONSTRAINT carts_payment_method_check,
    ADD CONSTRAINT carts_payment_method_check CHECK
        (payment_method IN ('stripe', 'payu', 'tatrapay', 'paypal', 'bank_transfer', 'cod', 'fake'));
ALTER TABLE orders DROP CONSTRAINT orders_payment_method_check,
    ADD CONSTRAINT orders_payment_method_check CHECK
        (payment_method IN ('stripe', 'payu', 'tatrapay', 'paypal', 'bank_transfer', 'cod', 'fake'));
ALTER TABLE payment_attempts DROP CONSTRAINT payment_attempts_method_check,
    ADD CONSTRAINT payment_attempts_method_check CHECK
        (method IN ('stripe', 'payu', 'tatrapay', 'paypal', 'bank_transfer', 'cod', 'fake')),
    ADD COLUMN capture_asked_at timestamptz,
    ADD COLUMN asked_since timestamptz,
    ADD COLUMN capture_id text;
COMMENT ON COLUMN payment_attempts.capture_asked_at IS
    'When PayPal was last asked to take the money; never set once final_at closed the attempt.';
COMMENT ON COLUMN payment_attempts.asked_since IS
    'From when the questions to PayPal are spread: its order was made, later its money asked for.';
COMMENT ON COLUMN payment_attempts.capture_id IS
    'The ID PayPal gave to the money it took; refunds go by it.';

CREATE UNIQUE INDEX payment_attempts_paypal ON payment_attempts (tenant_id, provider_ref)
    WHERE method = 'paypal';
CREATE POLICY paypal_scan ON payment_attempts FOR SELECT TO app_owner
    USING (method = 'paypal' AND provider_ref IS NOT NULL);
