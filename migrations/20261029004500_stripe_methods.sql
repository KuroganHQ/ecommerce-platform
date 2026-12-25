SET LOCAL lock_timeout = '5s';

ALTER TABLE payment_attempts
    ADD COLUMN paid_with text CHECK (paid_with ~ '^[a-z][a-z0-9_]{0,39}$');
COMMENT ON COLUMN payment_attempts.paid_with IS
    'What the customer paid with as the provider calls it (blik, p24, card, apple_pay); no account data.';

ALTER TABLE stripe_accounts ADD COLUMN capabilities jsonb NOT NULL DEFAULT '{}';
COMMENT ON COLUMN stripe_accounts.capabilities IS
    'The payment capabilities Stripe reported last, by its own names.';
