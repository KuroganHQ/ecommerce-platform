SET LOCAL lock_timeout = '5s';

ALTER TABLE shipments ADD COLUMN cod_minor bigint CHECK (cod_minor >= 0);
COMMENT ON COLUMN shipments.cod_minor IS
    'Cash on delivery the carrier was asked to collect, in the currency of the order; null on labels from before the column.';
