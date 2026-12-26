-- Use the same event classification at receipt, authorization and processing.
CREATE OR REPLACE FUNCTION blocks_cash(kind text, state text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT state IN ('received','requires_reconciliation') AND kind IN
        ('charge.refunded','charge.refund.updated','refund.created','refund.updated','refund.failed',
         'charge.dispute.created','charge.dispute.updated','charge.dispute.closed',
         'charge.dispute.funds_withdrawn','charge.dispute.funds_reinstated',
         'transfer.reversed','transfer.failed')
$$;

-- Earlier versions acknowledged these events without applying or verifying
-- their financial outcome. Preserve the event and ledger for operator review.
UPDATE payment_events SET state='requires_reconciliation',
       review_reason='previously observed payment risk needs review'
WHERE state='observed' AND blocks_cash(kind,'received');
