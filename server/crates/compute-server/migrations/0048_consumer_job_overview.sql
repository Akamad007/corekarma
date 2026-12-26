CREATE VIEW consumer_job_triage AS
SELECT j.id AS job, j.tenant, j.created,
       NOT j.cancelled AND EXISTS (
           SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state IN ('queued', 'leased')
       ) AS active,
       NOT j.cancelled AND EXISTS (
           SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state = 'leased'
       ) AS running,
       NOT j.cancelled AND EXISTS (
           SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state = 'queued'
       ) AS queued,
       (
           NOT j.cancelled AND NULLIF(j.pending_reason, '') IS NOT NULL AND EXISTS (
               SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state = 'queued'
           )
           OR EXISTS (
               SELECT 1 FROM tasks t
               WHERE t.job = j.id AND t.state IN ('failed', 'expired', 'completed_uncollected')
           )
           OR EXISTS (
               SELECT 1 FROM task_live_progress p
               WHERE p.job = j.id AND p.task_state = 'leased'
                 AND p.stage IN ('recovering', 'termination_unconfirmed')
           )
           OR EXISTS (
               SELECT 1 FROM task_live_progress p
               WHERE p.job = j.id AND p.task_state = 'awaiting_delivery' AND NOT p.ready_to_collect
           )
       ) AS attention,
       EXISTS (
           SELECT 1 FROM task_live_progress p
           WHERE p.job = j.id AND p.task_state = 'awaiting_delivery' AND p.ready_to_collect
       ) AS ready,
       EXISTS (
           SELECT 1 FROM tasks t WHERE t.job = j.id AND t.state = 'accepted'
       ) AS verified
FROM jobs j;

CREATE VIEW consumer_job_live_details AS
SELECT j.tenant, j.id AS job, jsonb_build_object(
    'job', j.id, 'label', names.label, 'template', j.definition->>'template',
    'created', j.created, 'cancelled', j.cancelled, 'pending_reason', j.pending_reason,
    'pending_reason_code', j.pending_reason_code, 'pending_reason_since', j.pending_reason_since,
    'pending_funding', j.pending_funding, 'task_count', jsonb_array_length(j.definition->'tasks'),
    'task_states', COALESCE(stats.states, '{}'::jsonb),
    'ready_to_collect', COALESCE(stats.ready, 0),
    'first_pickup_deadline', stats.first_pickup_deadline
) AS detail
FROM jobs j
LEFT JOIN consumer_job_names names ON names.job = j.id AND names.tenant = j.tenant
CROSS JOIN LATERAL (
    SELECT jsonb_object_agg(state, count) AS states, sum(ready)::bigint AS ready,
           min(first_pickup_deadline) AS first_pickup_deadline
    FROM (
        SELECT p.stage AS state, count(*) AS count,
               count(*) FILTER (WHERE p.ready_to_collect) AS ready,
               min(p.pickup_deadline) FILTER (WHERE p.ready_to_collect) AS first_pickup_deadline
        FROM task_live_progress p
        WHERE p.job = j.id
        GROUP BY p.stage
    ) totals
) stats;
