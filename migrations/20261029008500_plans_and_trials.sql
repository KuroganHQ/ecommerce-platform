ALTER TABLE platform.tenants
    ADD COLUMN trial_ends_at timestamptz,
    ADD COLUMN lapsed_at     timestamptz;

UPDATE platform.tenants t SET plan = 'trial', trial_ends_at = now() + interval '30 days'
WHERE signup_user_id IS NOT NULL
   OR EXISTS (SELECT 1 FROM platform.subscriptions s WHERE s.tenant_id = t.id);
UPDATE platform.tenants SET plan = 'standard' WHERE plan <> 'trial';

ALTER TABLE platform.tenants
    ADD CONSTRAINT tenants_plan CHECK (plan IN ('standard', 'trial')),
    ADD CONSTRAINT tenants_trial CHECK ((plan = 'trial') = (trial_ends_at IS NOT NULL));

UPDATE platform.subscriptions SET plan = 'grow' WHERE status IS NOT NULL;

ALTER TABLE platform.subscriptions
    ADD COLUMN currency         text CHECK (currency IN ('CZK', 'EUR')),
    ADD COLUMN billing_interval text CHECK (billing_interval IN ('month', 'year')),
    ADD COLUMN amount_minor     bigint,
    ADD CONSTRAINT subscriptions_plan CHECK (plan IN ('launch', 'grow', 'scale')),
    ADD CONSTRAINT subscriptions_plan_known CHECK (status IS NULL OR plan IS NOT NULL);

ALTER TABLE campaigns
    ADD COLUMN audience      bigint,
    ADD COLUMN refused_needs bigint,
    ADD COLUMN refused_left  bigint,
    ADD CONSTRAINT campaigns_refused CHECK ((refused_needs IS NULL) = (refused_left IS NULL));

CREATE INDEX email_messages_newsletters ON email_messages (tenant_id, created_at)
    WHERE template IN ('campaign', 'abandoned_cart', 'review_invite', 'watch_confirm', 'watch_alert');
