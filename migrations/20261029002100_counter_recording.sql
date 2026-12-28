SET LOCAL lock_timeout = '5s';

ALTER TABLE shipping_methods
    ADD COLUMN counter_recording_confirmed_at timestamptz,
    ADD COLUMN counter_recording_confirmed_by text,
    ADD CHECK ((counter_recording_confirmed_at IS NULL) = (counter_recording_confirmed_by IS NULL));
