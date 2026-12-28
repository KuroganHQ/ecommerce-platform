-- ECB euro reference rates: units of the currency per 1 EUR, x 1 000 000. Platform data, not
-- tenant-owned.
CREATE TABLE platform.ecb_rates (
    currency    text NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    fixing_date date NOT NULL,
    rate_micro  bigint NOT NULL CHECK (rate_micro > 0),
    fetched_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (currency, fixing_date)
);
GRANT SELECT, INSERT ON platform.ecb_rates TO app_runtime;
