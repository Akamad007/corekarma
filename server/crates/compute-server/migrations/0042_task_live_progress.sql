CREATE INDEX tasks_by_job_and_state ON tasks(job,state);

CREATE VIEW task_live_progress AS
SELECT t.job, t.state AS task_state,
       CASE WHEN t.state = 'leased' AND a.state IN (
           'started', 'recovering', 'cancel_requested', 'termination_unconfirmed'
       ) THEN a.state ELSE t.state END AS stage,
       COALESCE(t.state = 'awaiting_delivery' AND t.output_sha IS NOT NULL
           AND a.result_until > statement_timestamp() AND NOT n.revoked
           AND n.peer IS NOT NULL AND NOT j.cancelled, false) AS ready_to_collect,
       a.result_until AS pickup_deadline
  FROM tasks t
  JOIN jobs j ON j.id = t.job
 LEFT JOIN attempts a ON a.task = t.id AND a.fence = t.fence
                      AND t.state IN ('leased', 'awaiting_delivery')
 LEFT JOIN nodes n ON n.id = a.node AND t.state = 'awaiting_delivery';
