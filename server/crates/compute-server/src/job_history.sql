WITH page AS (
    SELECT j.id, j.created, j.occurrence, j.definition, j.deadline, j.cancelled,
           j.pending_reason, j.pending_reason_code, j.pending_reason_since, j.pending_funding,
           o.schedule_id IS NOT NULL AS scheduled
    FROM jobs j
    JOIN occurrences o ON o.id = j.occurrence
    LEFT JOIN consumer_job_triage triage ON triage.job = j.id
        AND $5::text IN ('active', 'attention', 'running', 'queued', 'ready', 'verified')
    WHERE j.tenant = $1
      AND (
          $2::timestamptz IS NULL
          OR ($6 AND (j.created, j.id) > ($2, $3))
          OR (NOT $6 AND (j.created, j.id) < ($2, $3))
      )
      AND (
          $4::text IS NULL
          OR strpos(j.id::text, lower($4)) > 0
          OR strpos(lower(j.definition->>'template'), lower($4)) > 0
          OR strpos(CASE j.definition->>'template'
              WHEN 'line-stats' THEN 'text statistics'
              WHEN 'wav-flac' THEN 'wav to flac conversion'
              WHEN 'vector-add' THEN 'gpu vector addition'
              WHEN 'embeddings' THEN 'gpu text embeddings'
          END, lower($4)) > 0
          OR EXISTS (
              -- Keep hashed name lookups within the requesting account.
              SELECT 1 FROM consumer_job_names n
              WHERE n.tenant = $1 AND n.job = j.id AND strpos(lower(n.label), lower($4)) > 0
          )
      )
      AND CASE $5::text
          WHEN 'active' THEN triage.active
          WHEN 'attention' THEN triage.attention
          WHEN 'running' THEN triage.running
          WHEN 'queued' THEN triage.queued
          WHEN 'pickup' THEN EXISTS (
              SELECT 1 FROM tasks WHERE job = j.id AND state = 'awaiting_delivery'
          )
          WHEN 'ready' THEN triage.ready
          WHEN 'verified' THEN triage.verified
          WHEN 'stop_unconfirmed' THEN EXISTS (
              SELECT 1 FROM task_live_progress WHERE job = j.id AND stage = 'termination_unconfirmed'
          )
          WHEN 'cancelled' THEN j.cancelled
          WHEN 'scheduled' THEN o.schedule_id IS NOT NULL
          WHEN 'immediate' THEN o.schedule_id IS NULL
          ELSE TRUE
      END
    ORDER BY
        CASE WHEN $6 THEN j.created END ASC, CASE WHEN $6 THEN j.id END ASC,
        CASE WHEN NOT $6 THEN j.created END DESC, CASE WHEN NOT $6 THEN j.id END DESC
    LIMIT $7
)
-- Live history shares its stage counts with batch polling and the overview.
-- The basic list keeps raw task states and reports no pickup count.
SELECT p.id, jsonb_build_object(
    'job', p.id, 'label', CASE WHEN $8 THEN live.detail->>'label' ELSE names.label END,
    'template', p.definition->>'template',
    'created', p.created, 'occurrence', p.occurrence, 'scheduled', p.scheduled, 'cancelled', p.cancelled,
    'pending_reason', p.pending_reason, 'pending_reason_code', p.pending_reason_code,
    'pending_reason_since', p.pending_reason_since, 'pending_funding', p.pending_funding,
    'asset', p.definition#>>'{quote,asset}', 'task_count', jsonb_array_length(p.definition->'tasks'),
    'task_states', CASE WHEN $8 THEN live.detail->'task_states' ELSE COALESCE(stats.states, '{}'::jsonb) END,
    'ready_to_collect', live.detail->'ready_to_collect',
    'first_start_deadline', CASE WHEN $8 THEN live.detail->'first_start_deadline'
                                 ELSE to_jsonb(stats.first_start_deadline) END
)
FROM page p
LEFT JOIN consumer_job_live_details live ON $8 AND live.job = p.id AND live.tenant = $1
LEFT JOIN consumer_job_names names ON NOT $8 AND names.job = p.id AND names.tenant = $1
LEFT JOIN LATERAL (
    SELECT jsonb_object_agg(state, n) AS states, min(first_start_deadline) AS first_start_deadline
    FROM (
        SELECT state, count(*) AS n,
               min(COALESCE(retry_until, p.deadline))
                   FILTER (WHERE state = 'queued' AND NOT p.cancelled) AS first_start_deadline
        FROM tasks WHERE NOT $8 AND job = p.id GROUP BY state
    ) counts
) stats ON TRUE
ORDER BY
    CASE WHEN $6 THEN p.created END ASC, CASE WHEN $6 THEN p.id END ASC,
    CASE WHEN NOT $6 THEN p.created END DESC, CASE WHEN NOT $6 THEN p.id END DESC;
