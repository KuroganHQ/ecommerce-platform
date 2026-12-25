SET LOCAL lock_timeout = '5s';

ALTER TABLE carrier_accounts
    DROP CONSTRAINT carrier_accounts_check_part_check,
    ADD CONSTRAINT carrier_accounts_check_part_check CHECK (check_part ~ '^[A-Z_]{3,20}$'),
    ADD COLUMN check_banks text[] NOT NULL DEFAULT '{}' CHECK (cardinality(check_banks) <= 20);
COMMENT ON COLUMN carrier_accounts.check_part IS
    'The part of the account that was refused: the currency of a point of sale (PayU), or BANK_TRANSFER, which the contract lacks (TatraPay).';
COMMENT ON COLUMN carrier_accounts.check_banks IS
    'The banks customers can pay from under the contract, as the last passed check named them (TatraPay).';
