WITH categories(category) AS (
    VALUES ('recent'), ('active'), ('attention'), ('running'), ('queued'), ('ready'), ('verified')
), ranked AS (
    SELECT p.job, f.category,
           row_number() OVER (
               PARTITION BY f.category
               ORDER BY CASE WHEN f.category = 'ready' THEN (
                   SELECT min(t.pickup_deadline)
                   FROM task_live_progress t
                   WHERE t.job = p.job AND t.task_state = 'awaiting_delivery'
                        AND t.ready_to_collect
               ) END,
                    CASE WHEN f.category = 'queued' THEN (
                        SELECT min(t.start_deadline) FROM task_live_progress t
                        WHERE t.job = p.job AND t.task_state = 'queued'
                    ) END, p.created DESC, p.job DESC
           ) AS position,
           count(*) OVER (PARTITION BY f.category) AS total
    FROM consumer_job_triage p
    CROSS JOIN LATERAL (
        VALUES ('recent', true), ('active', p.active), ('attention', p.attention),
               ('running', p.running), ('queued', p.queued), ('ready', p.ready), ('verified', p.verified)
    ) f(category, included)
    WHERE p.tenant = $1 AND f.included
), shortlist AS MATERIALIZED (
    SELECT job, category, position, total FROM ranked WHERE position <= 6
), details AS MATERIALIZED (
    SELECT job, detail FROM consumer_job_live_details
    WHERE tenant = $1 AND job IN (SELECT job FROM shortlist)
), grouped AS (
    SELECT s.category, max(s.total) AS total, jsonb_agg(d.detail ORDER BY s.position) AS jobs
    FROM shortlist s
    JOIN details d ON d.job = s.job
    GROUP BY s.category
)
SELECT jsonb_build_object(
    'sampled_at', statement_timestamp(),
    'sections', jsonb_object_agg(c.category, jsonb_build_object(
        'count', COALESCE(g.total, 0), 'jobs', COALESCE(g.jobs, '[]'::jsonb)
    ))
)
FROM categories c
LEFT JOIN grouped g ON g.category = c.category;
