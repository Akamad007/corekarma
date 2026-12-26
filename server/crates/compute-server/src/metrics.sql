-- One statement snapshot. Join each queued job once, even for very large arrays.
WITH queue AS (
    SELECT COALESCE(sum(q.n),0)::bigint AS queued_tasks,
           GREATEST(EXTRACT(EPOCH FROM statement_timestamp()-min(j.created))::bigint,0)
               AS oldest_queued_job_seconds
    FROM (SELECT job, count(*) AS n FROM tasks WHERE state='queued' GROUP BY job) q
    JOIN jobs j ON j.id=q.job
), live AS (
    -- Match the allocation check in db.rs. Recovering attempts already confirmed a stop.
    SELECT count(*) FILTER (WHERE state IN ('leased','started','cancel_requested','termination_unconfirmed'))
               AS allocations,
           count(*) FILTER (WHERE state='cancel_requested') AS cancellation_requests_pending,
           count(*) FILTER (WHERE state='termination_unconfirmed') AS terminations_unconfirmed,
           count(*) FILTER (WHERE state='recovering') AS recovering_attempts,
           count(*) FILTER (WHERE state='awaiting_delivery') AS results_awaiting_delivery
    FROM attempts
    WHERE state IN ('leased','started','cancel_requested','termination_unconfirmed',
                    'recovering','awaiting_delivery')
), events AS (
    SELECT count(*) FILTER (WHERE kind='attempt.fenced') AS fenced_attempts_total,
           count(*) FILTER (WHERE kind='policy.denied') AS policy_denials_total
    FROM outbox WHERE kind IN ('attempt.fenced','policy.denied')
)
SELECT queue.*, live.*, events.*,
       (SELECT count(*) FROM tasks WHERE state='failed') AS failed_tasks,
       (SELECT count(*) FROM holds WHERE state='held') AS active_holds,
       (SELECT count(*) FROM payment_events WHERE state='requires_reconciliation')
           AS payment_events_requiring_reconciliation,
       (SELECT count(*) FROM payment_operations WHERE state='requires_reconciliation')
           AS payment_operations_requiring_reconciliation,
       (SELECT COALESCE(EXTRACT(EPOCH FROM statement_timestamp()-min(next_at))::bigint,0)
        FROM schedules WHERE NOT paused AND next_at < statement_timestamp()) AS scheduler_lag_seconds
FROM queue CROSS JOIN live CROSS JOIN events
