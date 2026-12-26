-- Match the effective deadline used by dispatch, including recovery requeues.
CREATE OR REPLACE VIEW task_live_progress AS
SELECT t.job, t.state AS task_state,
       CASE WHEN t.state = 'leased' AND a.state IN (
           'started', 'recovering', 'cancel_requested', 'termination_unconfirmed'
       ) THEN a.state ELSE t.state END AS stage,
       COALESCE(t.state = 'awaiting_delivery' AND t.output_sha IS NOT NULL
           AND a.result_until > statement_timestamp() AND NOT n.revoked
           AND n.peer IS NOT NULL AND NOT j.cancelled, false) AS ready_to_collect,
       a.result_until AS pickup_deadline, t.id AS task,
       CASE WHEN t.state = 'queued' AND NOT j.cancelled
            THEN COALESCE(t.retry_until, j.deadline) END AS start_deadline
  FROM tasks t
  JOIN jobs j ON j.id = t.job
 LEFT JOIN attempts a ON a.task = t.id AND a.fence = t.fence
                      AND t.state IN ('leased', 'awaiting_delivery')
 LEFT JOIN nodes n ON n.id = a.node AND t.state = 'awaiting_delivery';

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
        FROM task_live_progress p
        WHERE p.job = j.id
        GROUP BY p.stage
    ) totals
) stats;
