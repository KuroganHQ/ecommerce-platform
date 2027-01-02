-- The host as the merchant typed it. `address` leaves out `www.` and only tells old shops apart;
-- a key goes to no other host than this one.
ALTER TABLE move_sources ADD COLUMN typed_address text;
CREATE POLICY shop310_backfill ON move_sources TO app_owner USING (true) WITH CHECK (true);
UPDATE move_sources SET typed_address = address;
DROP POLICY shop310_backfill ON move_sources;
ALTER TABLE move_sources ALTER COLUMN typed_address SET NOT NULL,
    ADD CHECK (length(typed_address) BETWEEN 3 AND 500);
