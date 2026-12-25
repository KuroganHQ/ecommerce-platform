SET LOCAL lock_timeout = '5s';

ALTER TABLE carrier_accounts
    ADD COLUMN check_part text CHECK (check_part ~ '^[A-Z]{3}$');
COMMENT ON COLUMN carrier_accounts.check_part IS
    'The part of the account that was refused: the currency of a point of sale (PayU).';
