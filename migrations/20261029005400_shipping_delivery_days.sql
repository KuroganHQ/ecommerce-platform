-- Working days from the order to the delivery, as the shop entered them. NULL promises nothing.
ALTER TABLE shipping_methods
    ADD COLUMN delivery_days_from smallint,
    ADD COLUMN delivery_days_to smallint,
    ADD CHECK (num_nulls(delivery_days_from, delivery_days_to) IN (0, 2)
        AND delivery_days_from >= 0
        AND delivery_days_to BETWEEN delivery_days_from AND 60);
