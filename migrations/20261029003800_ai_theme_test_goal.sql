ALTER TABLE ai_theme_runs
    ADD COLUMN test_goal text
        CHECK (test_goal IN ('add_to_cart', 'reach_checkout', 'find_products', 'other'));
