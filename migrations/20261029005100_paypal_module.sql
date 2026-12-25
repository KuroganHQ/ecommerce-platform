SET LOCAL lock_timeout = '5s';

ALTER TABLE carrier_accounts
    DROP CONSTRAINT carrier_accounts_check_part_check,
    ADD CONSTRAINT carrier_accounts_check_part_check CHECK (check_part ~ '^[A-Z_]{3,20}$'),
    ADD COLUMN hook_id text CHECK (hook_id ~ '^[A-Za-z0-9]{1,64}$'),
    ADD COLUMN hook_hash bytea CHECK (octet_length(hook_hash) = 32),
    ADD CONSTRAINT carrier_accounts_hook_check CHECK ((hook_id IS NULL) = (hook_hash IS NULL));
COMMENT ON COLUMN carrier_accounts.hook_id IS
    'The ID PayPal gave to the address its messages for this shop go to.';
COMMENT ON COLUMN carrier_accounts.hook_hash IS
    'SHA-256 of the random part of that address. The part itself is known to PayPal only.';
