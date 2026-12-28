SET LOCAL lock_timeout = '5s';

ALTER TABLE carrier_accounts ADD COLUMN takes_cash boolean NOT NULL DEFAULT true;
COMMENT ON COLUMN carrier_accounts.takes_cash IS
    'Whether the contract with the carrier has cash on delivery; without it checkout offers none.';
