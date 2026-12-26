WITH due_retries AS (
    SELECT id
    FROM tasks
    WHERE state = 'queued' AND retry_until <= statement_timestamp()
    ORDER BY retry_until, id
    LIMIT 512 FOR UPDATE SKIP LOCKED
), due_initial AS (
    SELECT t.id
    FROM jobs j
    JOIN tasks t ON t.job = j.id
    WHERE j.deadline <= statement_timestamp() AND t.state = 'queued' AND t.retry_until IS NULL
    ORDER BY j.deadline, j.id, t.shard
    LIMIT 512 FOR UPDATE OF t SKIP LOCKED
)
UPDATE tasks t
SET state = CASE WHEN t.retry_until IS NOT NULL AND t.gpu_retry IS NOT NULL
                 THEN 'failed' ELSE 'expired' END,
    gpu_retry = CASE WHEN t.retry_until IS NOT NULL AND t.gpu_retry IS NOT NULL
                     THEN jsonb_set(t.gpu_retry, '{outcome}', '"retry_deadline"')
                     ELSE t.gpu_retry END
FROM (
    SELECT id FROM due_retries
    UNION ALL
    SELECT id FROM due_initial
) due
WHERE t.id = due.id AND t.state = 'queued';
