-- A stale check-in changes presentation, not the attempt fence or lease.
CREATE FUNCTION task_display_stage(task_state text, attempt_state text, provider_seen timestamptz)
RETURNS text LANGUAGE sql STABLE PARALLEL SAFE
RETURN CASE
    WHEN task_state = 'leased' AND attempt_state IN ('leased', 'started')
      AND (provider_seen IS NULL OR provider_seen <= statement_timestamp() - interval '30 seconds')
      THEN 'recovering'
    WHEN task_state = 'leased' AND attempt_state IN (
        'started', 'recovering', 'cancel_requested', 'termination_unconfirmed'
    ) THEN attempt_state
    ELSE task_state
END;

CREATE OR REPLACE VIEW task_live_progress AS
SELECT t.job, t.state AS task_state,
       task_display_stage(t.state, a.state, n.last_seen) AS stage,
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
  LEFT JOIN nodes n ON n.id = a.node;
