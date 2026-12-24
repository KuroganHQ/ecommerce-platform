SET LOCAL lock_timeout = '5s';

ALTER TABLE carts
    ADD COLUMN company        jsonb CHECK (jsonb_typeof(company) = 'object'),
    ADD COLUMN vies_check     jsonb CHECK (jsonb_typeof(vies_check) = 'object'),
    ADD COLUMN pickup_country text CHECK (pickup_country ~ '^[A-Z]{2}$');

ALTER TABLE orders
    ADD COLUMN company      jsonb CHECK (jsonb_typeof(company) = 'object'),
    ADD COLUMN vat_decision jsonb CHECK (jsonb_typeof(vat_decision) = 'object');
