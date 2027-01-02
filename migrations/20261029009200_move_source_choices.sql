-- What the merchant said about the old shop and is no secret: which shop it is, where it sells from, whether
-- its prices hold VAT. The next run of the same shop starts with it; keys and links still end with their run.
ALTER TABLE move_sources ADD COLUMN choices jsonb NOT NULL DEFAULT '{}'
    CHECK (jsonb_typeof(choices) = 'object');
