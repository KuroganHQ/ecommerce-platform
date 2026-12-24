-- SHOP-177: what the A/B test a run builds the new version for should improve; NULL: a normal edit.
ALTER TABLE ai_theme_runs
    ADD COLUMN test_goal text
        CHECK (test_goal IN ('add_to_cart', 'reach_checkout', 'find_products', 'other'));
