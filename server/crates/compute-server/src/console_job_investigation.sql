WITH cursor AS (
    SELECT t.shard, a.fence
    FROM tasks t JOIN attempts a ON a.task = t.id
    WHERE t.job = $1 AND a.id = $2
)
SELECT jsonb_build_object(
    'attempt', a.id, 'task', t.id, 'shard', t.shard, 'fence', a.fence,
    'task_state', t.state, 'state', a.state, 'started', a.started_at,
    'task_state', t.state, 'state', a.state, 'activity', compute_attempt_activity(a.id),
    'reconnect_until', a.recover_until, 'pickup_until', a.result_until,
    'cpu_us', a.receipt->>'cpu_us', 'meter', a.manifest#>>'{quote,meter}',
    'asset', COALESCE(h.asset, a.manifest#>>'{quote,asset}'),
    'provider', n.id, 'provider_owner', owner.name,
    'provider_last_seen', n.last_seen, 'provider_revoked', n.revoked,
    'hold', CASE WHEN h.attempt IS NOT NULL THEN jsonb_build_object(
        'state', h.state, 'maximum', h.maximum::text, 'charged', h.charged::text
    ) END
)
FROM tasks t
JOIN attempts a ON a.task = t.id
JOIN nodes n ON n.id = a.node
JOIN accounts owner ON owner.id = n.owner_id
LEFT JOIN holds h ON h.attempt = a.id
LEFT JOIN cursor c ON true
WHERE t.job = $1 AND (
    $2::uuid IS NULL OR t.shard > c.shard OR (t.shard = c.shard AND a.fence < c.fence)
)
ORDER BY t.shard, a.fence DESC
LIMIT $3
