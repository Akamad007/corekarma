SELECT jsonb_build_object('job', j.id, 'account', j.tenant, 'template', j.definition->>'template',
    'created', j.created, 'pending_reason', j.pending_reason, 'state', attention.state)
FROM jobs j
CROSS JOIN LATERAL (
    SELECT CASE
        WHEN EXISTS (SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state = 'termination_unconfirmed')
            THEN 'termination_unconfirmed'
        WHEN EXISTS (SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state = 'failed') THEN 'failed'
        WHEN EXISTS (SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state = 'expired') THEN 'expired'
        WHEN EXISTS (SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state = 'completed_uncollected')
            THEN 'completed_uncollected'
        WHEN j.pending_reason IS NOT NULL AND
            EXISTS (SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state = 'queued') THEN 'queued'
    END AS state
) attention
WHERE j.tenant = $1 AND attention.state IS NOT NULL
ORDER BY j.created DESC, j.id DESC
LIMIT 5
