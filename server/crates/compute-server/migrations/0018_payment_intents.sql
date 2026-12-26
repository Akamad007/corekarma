-- The start time of a pre-upgrade unbound Checkout is unknown. Only a
-- verified provider event (or operator reconciliation) may attach its session.
ALTER TABLE purchases ADD COLUMN checkout_started timestamptz;
CREATE TABLE onboarding_intents (
    owner_id uuid PRIMARY KEY REFERENCES accounts,
    started timestamptz NOT NULL DEFAULT clock_timestamp()
);
ALTER TABLE payment_operations ADD COLUMN order_id uuid REFERENCES purchases;
UPDATE payment_operations o SET order_id=p.id
FROM purchases p WHERE o.kind='refund' AND o.account=p.customer
AND o.related_id=p.payment_intent;
-- Preserve legacy rows without a matching purchase for operator review.
UPDATE payment_operations SET state='requires_reconciliation',review_reason='missing purchase binding'
WHERE kind='refund' AND order_id IS NULL AND state IN ('requested','submitted');
ALTER TABLE payment_operations ADD CONSTRAINT payment_order_binding
CHECK ((kind='refund' AND order_id IS NOT NULL) OR (kind='transfer' AND order_id IS NULL)
       OR (kind='refund' AND state IN ('settled','failed','requires_reconciliation')));
CREATE UNIQUE INDEX payment_operation_external ON payment_operations(kind, external_id)
WHERE external_id IS NOT NULL;
