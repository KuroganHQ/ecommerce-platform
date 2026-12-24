SET LOCAL lock_timeout = '5s';

DELETE FROM platform.checkout_origins o USING platform.domains d
WHERE d.hostname = o.hostname AND d.verified_at IS NULL;
DELETE FROM platform.hostname_claims c USING platform.domains d
WHERE d.hostname = c.hostname AND d.tenant_id = c.tenant_id AND d.verified_at IS NULL
  AND NOT c.platform_issued;

ALTER TABLE platform.domains
    DROP CONSTRAINT domains_pkey,
    ADD PRIMARY KEY (tenant_id, hostname),
    ADD COLUMN dns_check      jsonb,
    ADD COLUMN certificate_at timestamptz,
    ADD COLUMN checked_at     timestamptz,
    ADD COLUMN next_check_at  timestamptz,
    ADD COLUMN check_until    timestamptz;
CREATE UNIQUE INDEX domains_one_holder ON platform.domains (hostname) WHERE verified_at IS NOT NULL;

DROP TRIGGER domain_inserted ON platform.domains;
DROP FUNCTION platform.domain_inserted();

CREATE FUNCTION platform.refuse_account_hostname() RETURNS trigger
LANGUAGE plpgsql
SET search_path = ''
AS $$
BEGIN
    PERFORM pg_advisory_xact_lock('platform.account_domains'::regclass::oid::bigint);
    IF EXISTS (SELECT 1 FROM platform.account_domains a
               WHERE NEW.hostname = a.domain OR NEW.hostname LIKE '%.' || a.domain) THEN
        RAISE EXCEPTION 'hostname % is under an account domain', NEW.hostname
            USING ERRCODE = 'check_violation', CONSTRAINT = 'account_domain';
    END IF;
    RETURN NULL;
END
$$;

CREATE FUNCTION platform.domain_proven() RETURNS trigger
LANGUAGE plpgsql
SET search_path = ''
AS $$
BEGIN
    INSERT INTO platform.hostname_claims (hostname, tenant_id) VALUES (NEW.hostname, NEW.tenant_id)
    ON CONFLICT (hostname) DO NOTHING;
    IF (SELECT tenant_id FROM platform.hostname_claims WHERE hostname = NEW.hostname)
       <> NEW.tenant_id THEN
        RAISE EXCEPTION 'hostname % belonged to another tenant', NEW.hostname
            USING ERRCODE = 'unique_violation', CONSTRAINT = 'hostname_claims_pkey';
    END IF;
    INSERT INTO platform.checkout_origins (scheme, hostname, port, tenant_id, market_id)
    VALUES ('https', NEW.hostname, 443, NEW.tenant_id, NEW.market_id);
    RETURN NULL;
END
$$;

-- Postgres fires triggers of one event in name order: the account check runs before the claim.
CREATE TRIGGER domain_account_check AFTER INSERT ON platform.domains
    FOR EACH ROW EXECUTE FUNCTION platform.refuse_account_hostname();
CREATE TRIGGER domain_account_check_proven AFTER UPDATE OF verified_at ON platform.domains
    FOR EACH ROW WHEN (OLD.verified_at IS NULL AND NEW.verified_at IS NOT NULL)
    EXECUTE FUNCTION platform.refuse_account_hostname();
CREATE TRIGGER domain_inserted_proven AFTER INSERT ON platform.domains
    FOR EACH ROW WHEN (NEW.verified_at IS NOT NULL)
    EXECUTE FUNCTION platform.domain_proven();
CREATE TRIGGER domain_updated_proven AFTER UPDATE OF verified_at ON platform.domains
    FOR EACH ROW WHEN (OLD.verified_at IS NULL AND NEW.verified_at IS NOT NULL)
    EXECUTE FUNCTION platform.domain_proven();

-- app_runtime may not delete checkout origins itself; the claim stays.
CREATE FUNCTION platform.domain_removed() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = ''
AS $$
BEGIN
    DELETE FROM platform.checkout_origins
    WHERE hostname = OLD.hostname AND tenant_id = OLD.tenant_id AND market_id = OLD.market_id;
    RETURN OLD;
END
$$;
CREATE TRIGGER domain_removed BEFORE DELETE ON platform.domains
    FOR EACH ROW EXECUTE FUNCTION platform.domain_removed();
REVOKE ALL ON FUNCTION platform.domain_removed() FROM PUBLIC;
