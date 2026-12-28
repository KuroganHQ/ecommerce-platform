SET LOCAL lock_timeout = '5s';
ALTER TABLE payment_methods DROP CONSTRAINT payment_methods_kind_check,
    ADD CONSTRAINT payment_methods_kind_check
        CHECK (kind IN ('stripe', 'payu', 'bank_transfer', 'cod', 'fake'));
ALTER TABLE carts DROP CONSTRAINT carts_payment_method_check,
    ADD CONSTRAINT carts_payment_method_check
        CHECK (payment_method IN ('stripe', 'payu', 'bank_transfer', 'cod', 'fake'));
ALTER TABLE orders DROP CONSTRAINT orders_payment_method_check,
    ADD CONSTRAINT orders_payment_method_check
        CHECK (payment_method IN ('stripe', 'payu', 'bank_transfer', 'cod', 'fake'));
ALTER TABLE payment_attempts DROP CONSTRAINT payment_attempts_method_check,
    ADD CONSTRAINT payment_attempts_method_check
        CHECK (method IN ('stripe', 'payu', 'bank_transfer', 'cod', 'fake')),
    ADD COLUMN payment_link text,
    ADD COLUMN start_no integer NOT NULL DEFAULT 0,
    ADD COLUMN start_at timestamptz,
    ADD COLUMN final_at timestamptz;
ALTER TABLE platform.provider_events DROP CONSTRAINT provider_events_provider_check,
    ADD CONSTRAINT provider_events_provider_check CHECK (provider IN ('stripe', 'payu'));
