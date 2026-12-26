SELECT j.id,
       EXISTS (SELECT FROM tasks t WHERE t.job = j.id AND t.state IN ('queued', 'leased')) AS in_progress,
       ((NOT j.cancelled AND j.pending_reason IS NOT NULL AND EXISTS (
            SELECT FROM tasks t WHERE t.job = j.id AND t.state = 'queued'
        )) OR EXISTS (
            SELECT FROM tasks t WHERE t.job = j.id AND t.state IN ('failed', 'expired', 'completed_uncollected')
        ) OR EXISTS (
            SELECT FROM task_live_progress p WHERE p.job = j.id AND p.task_state = 'leased'
              AND p.stage IN ('recovering', 'termination_unconfirmed')
        ) OR EXISTS (
            SELECT FROM task_live_progress p WHERE p.job = j.id AND p.task_state = 'awaiting_delivery'
              AND NOT p.ready_to_collect
        )) AS needs_attention,
       EXISTS (
           SELECT FROM task_live_progress p WHERE p.job = j.id AND p.task_state = 'awaiting_delivery'
             AND p.ready_to_collect
       ) AS ready_to_collect
  FROM jobs j WHERE j.tenant = $1 AND j.id = ANY($2::uuid[]);
