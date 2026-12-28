ALTER TABLE markets
    ADD COLUMN returns_days smallint CHECK (returns_days BETWEEN 14 AND 365),
    ADD COLUMN returns_free boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT markets_returns_free_days CHECK (NOT returns_free OR returns_days IS NOT NULL);
