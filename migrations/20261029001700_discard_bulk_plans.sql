ALTER TABLE ai_bulk_plans DROP CONSTRAINT ai_bulk_plans_status_check;
ALTER TABLE ai_bulk_plans ADD CONSTRAINT ai_bulk_plans_status_check
    CHECK (status IN ('pending', 'ready', 'rejected', 'applying', 'applied', 'failed', 'discarded'));
