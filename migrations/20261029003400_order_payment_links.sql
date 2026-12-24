SET LOCAL lock_timeout = '5s';

ALTER TABLE order_tokens ADD COLUMN can_pay boolean NOT NULL DEFAULT false;
