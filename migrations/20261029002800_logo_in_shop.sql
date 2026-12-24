SET LOCAL lock_timeout = '5s';

ALTER TABLE email_settings
    ADD COLUMN logo_in_shop boolean NOT NULL DEFAULT false;
