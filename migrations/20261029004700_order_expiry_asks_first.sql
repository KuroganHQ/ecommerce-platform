SET LOCAL lock_timeout = '5s';
ALTER TABLE orders ADD COLUMN expiry_next_at timestamptz;
CREATE POLICY change_waits ON orders FOR SELECT TO app_owner
    USING (expiry_next_at > now() AND EXISTS (
        SELECT FROM order_edits e
        WHERE e.tenant_id = orders.tenant_id AND e.order_id = orders.id
          AND e.status = 'waiting'));

CREATE OR REPLACE FUNCTION platform.due_payment_expiries(max_rows integer)
RETURNS TABLE (tenant_id uuid, order_id uuid)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT o.tenant_id, o.id FROM public.orders o
    WHERE o.status = 'pending' AND o.payment_expires_at IS NOT NULL
      AND o.payment_expires_at < now()
      AND (o.expiry_next_at IS NULL OR o.expiry_next_at <= now())
    ORDER BY coalesce(o.expiry_next_at, o.payment_expires_at)
    LIMIT least(greatest(max_rows, 1), 1000)
$$;

CREATE OR REPLACE FUNCTION platform.due_order_edit_expiries(max_rows integer)
RETURNS TABLE (tenant_id uuid, order_id uuid)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = ''
AS $$
    SELECT e.tenant_id, e.order_id FROM public.order_edits e
    LEFT JOIN public.orders o ON o.id = e.order_id AND o.tenant_id = e.tenant_id
    WHERE e.status = 'waiting' AND e.expires_at < now()
      AND (o.expiry_next_at IS NULL OR o.expiry_next_at <= now())
    ORDER BY coalesce(o.expiry_next_at, e.expires_at)
    LIMIT least(greatest(max_rows, 1), 1000)
$$;
