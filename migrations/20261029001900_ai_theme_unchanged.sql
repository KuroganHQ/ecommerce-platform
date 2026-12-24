-- An AI theme edit that ends with "nothing to change, and here is why" is not a failure.
ALTER TABLE ai_theme_runs
    DROP CONSTRAINT ai_theme_runs_status_check,
    ADD CONSTRAINT ai_theme_runs_status_check
        CHECK (status IN ('queued', 'running', 'succeeded', 'unchanged', 'failed', 'cancelled',
                          'accepted', 'discarded'));
