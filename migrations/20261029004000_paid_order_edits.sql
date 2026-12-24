SET LOCAL lock_timeout = '5s';

ALTER TABLE order_edits ADD COLUMN taxed_on date;

ALTER TABLE invoices
    ADD COLUMN edit_id uuid,
    ADD CONSTRAINT invoices_edit_fk FOREIGN KEY (tenant_id, edit_id)
        REFERENCES order_edits (tenant_id, id);
ALTER TABLE refunds
    ADD COLUMN edit_id uuid,
    ADD CONSTRAINT refunds_edit_fk FOREIGN KEY (tenant_id, edit_id)
        REFERENCES order_edits (tenant_id, id);

DROP INDEX invoices_one_per_order;
CREATE UNIQUE INDEX invoices_one_per_order_and_edit ON invoices (tenant_id, order_id, edit_id)
    NULLS NOT DISTINCT WHERE kind = 'invoice';
