ALTER TABLE ai_proposals
    DROP CONSTRAINT ai_proposals_kind_check,
    DROP CONSTRAINT ai_proposals_entity_type_check,
    ADD CONSTRAINT ai_proposals_kind_check
        CHECK (kind IN ('product_description', 'seo', 'category_description', 'translate',
                        'shop_start')),
    ADD CONSTRAINT ai_proposals_entity_type_check
        CHECK (entity_type IN ('product', 'category', 'page', 'menu', 'shop')
               AND (kind = 'shop_start') = (entity_type = 'shop'));
