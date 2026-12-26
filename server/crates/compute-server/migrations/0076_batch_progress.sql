-- Only leases and pending transfers need a live attempt and provider lookup.
-- For other states the outer job already supplies cancellation and deadline.
CREATE OR REPLACE VIEW consumer_job_live_details AS
SELECT j.tenant, j.id AS job, jsonb_build_object(
    'job', j.id, 'label', names.label, 'template', j.definition->>'template',
    'created', j.created, 'cancelled', j.cancelled, 'pending_reason', j.pending_reason,
    'pending_reason_code', j.pending_reason_code, 'pending_reason_since', j.pending_reason_since,
    'pending_funding', j.pending_funding, 'task_count', jsonb_array_length(j.definition->'tasks'),
    'task_states', COALESCE(stats.states, '{}'::jsonb),
    'ready_to_collect', COALESCE(stats.ready, 0),
    'first_pickup_deadline', stats.first_pickup_deadline,
    'first_start_deadline', stats.first_start_deadline
) AS detail
FROM jobs j
LEFT JOIN consumer_job_names names ON names.job = j.id AND names.tenant = j.tenant
CROSS JOIN LATERAL (
    SELECT jsonb_object_agg(state, count) AS states, sum(ready)::bigint AS ready,
           min(first_pickup_deadline) AS first_pickup_deadline,
           min(first_start_deadline) AS first_start_deadline
    FROM (
        SELECT p.stage AS state, count(*) AS count,
               count(*) FILTER (WHERE p.ready_to_collect) AS ready,
               min(p.pickup_deadline) FILTER (WHERE p.ready_to_collect) AS first_pickup_deadline,
               min(p.start_deadline) AS first_start_deadline
        FROM (
            SELECT stage, ready_to_collect, pickup_deadline, start_deadline
            FROM task_live_progress
            WHERE job = j.id AND task_state IN ('leased', 'awaiting_delivery')
            UNION ALL
            SELECT state, false, NULL::timestamptz,
                   CASE WHEN state = 'queued' AND NOT j.cancelled THEN COALESCE(retry_until, j.deadline) END
            FROM tasks
            WHERE job = j.id AND state NOT IN ('leased', 'awaiting_delivery')
        ) p
        GROUP BY p.stage
    ) totals
) stats;
