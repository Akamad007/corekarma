-- Read only timeline milestones. Audit payloads can contain private details
-- and are not part of this projection.
CREATE FUNCTION compute_attempt_activity(p_attempt uuid)
RETURNS jsonb
LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object(
        'assigned', a.manifest->'issued',
        'started', a.started_at,
        'output_available', a.result_available_at,
        'transfer_observed', (
            SELECT r.observed_at
            FROM transfer_grants g
            JOIN transfer_receipts r ON r.transfer = g.id
            WHERE t.accepted = a.id AND g.attempt = a.id AND g.permit = t.delivery_receipt->'permit'
            LIMIT 1
        ),
        'result.received', CASE WHEN t.accepted = a.id THEN COALESCE(
            (SELECT e.recorded_at FROM attempt_evidence e WHERE e.attempt = a.id AND e.kind = 'validation'),
            (SELECT min(created) FROM outbox WHERE entity = a.id AND kind = 'result.received')
        ) END
    ) || COALESCE((
        SELECT jsonb_object_agg(kind, occurred_at)
        FROM (
            SELECT kind, min(created) AS occurred_at
            FROM outbox
            WHERE entity = a.id AND kind IN (
                'result.pickup_expired',
                'result.lost',
                'result.copy_lost',
                'attempt.fenced',
                'attempt.termination_confirmed',
                'attempt.pool_withdrawn',
                'attempt.account_disabled'
            )
            GROUP BY kind
        ) activity
    ), '{}'::jsonb)
    FROM attempts a JOIN tasks t ON t.id = a.task
    WHERE a.id = p_attempt
$$;
