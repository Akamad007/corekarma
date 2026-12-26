-- Keep counts, provider stop status and task rows in the same MVCC snapshot.
-- Extract the large task-input array once for the bounded page of task rows.
WITH job_scope AS MATERIALIZED (
  SELECT j.id, j.tenant, j.occurrence, j.created, j.deadline, j.cancelled,
         j.pending_reason, j.pending_reason_code, j.pending_reason_since, j.pending_funding,
         j.definition - 'tasks' AS definition,
         j.definition->'tasks' AS task_inputs,
         COALESCE(cursor.shard,-1) AS after_shard,
         original.id AS source_job, copy.source_shards
  FROM jobs j
  LEFT JOIN tasks cursor ON cursor.id=$3 AND cursor.job=j.id
  LEFT JOIN job_copy_sources copy ON copy.job=j.id
  LEFT JOIN jobs original ON original.id=copy.source_job AND original.tenant=j.tenant
  WHERE j.id=$1 AND j.tenant=$2 AND ($3::uuid IS NULL OR cursor.id IS NOT NULL)
),
task_page AS (
  SELECT t.shard, jsonb_build_object(
       'attempt_history',COALESCE((SELECT jsonb_agg(prev.id ORDER BY prev.fence)
                                   FROM attempts prev WHERE prev.task=t.id),'[]'::jsonb),
       'task',t.id,'attempt',a.id,'shard',t.shard,'state',t.state,
      'source_shard',CASE WHEN j.source_job IS NOT NULL THEN
        CASE WHEN j.source_shards IS NULL THEN t.shard ELSE j.source_shards[t.shard + 1] END
      END,
   'input',j.task_inputs->t.shard,
  'output_sha256',t.output_sha,'receipt',a.receipt,
   'download_until',a.result_until,'reconnect_until',LEAST(a.recover_until,a.expires),'attempt_state',a.state,
   'stage',task_display_stage(t.state,a.state,n.last_seen),
   'provider_last_seen',CASE WHEN t.state='leased' THEN n.last_seen END,
   'started_at',a.started_at,'relocations',t.relocations,
      'start_deadline',CASE WHEN t.state IN ('queued','expired') AND NOT j.cancelled THEN COALESCE(t.retry_until,j.deadline) END,
   'previous_attempt_state',prior.state,
   'issue',COALESCE(CASE WHEN t.state='queued' OR
          (t.state='failed' AND (t.gpu_retry->>'outcome'='retry_deadline'
            OR COALESCE(a.id,prior.id)=(t.gpu_retry->>'attempt')::uuid))
        THEN gpu_memory_failure_detail((t.gpu_retry->>'attempt')::uuid)||t.gpu_retry END,issue.summary),
   'can_download',
    COALESCE(t.state IN ('awaiting_delivery','accepted') AND t.output_sha IS NOT NULL
      AND a.result_until>statement_timestamp()
      AND NOT n.revoked AND n.peer IS NOT NULL AND (NOT j.cancelled OR t.accepted=a.id),false),
       'pending_reason',CASE WHEN t.state='queued'
                             THEN COALESCE(j.pending_reason,'waiting for an eligible provider') END
   ) AS detail
   FROM job_scope j
   CROSS JOIN LATERAL (
     SELECT t.id,t.job,t.shard,t.state,t.output_sha,t.fence,t.accepted,t.relocations,t.retry_until,t.gpu_retry FROM tasks t
       WHERE t.job=j.id AND t.shard>j.after_shard
       AND ($7::integer IS NULL OR t.shard=$7)
     AND (NOT $6 OR t.state IN ('failed','expired','completed_uncollected')
       OR (t.state='leased' AND EXISTS (
         SELECT FROM task_live_progress p WHERE p.task=t.id AND p.stage='recovering'
       )))
       AND (NOT $5 OR t.id IN (
       SELECT p.task FROM task_live_progress p
       WHERE p.job=j.id AND p.task_state='awaiting_delivery' AND p.ready_to_collect
     ))
     ORDER BY t.shard LIMIT $4
   ) t
   LEFT JOIN attempts a ON t.id=a.task AND t.fence=a.fence
   LEFT JOIN LATERAL (
     SELECT prev.id,prev.state FROM attempts prev
     WHERE prev.task=t.id AND prev.fence<t.fence ORDER BY prev.fence DESC LIMIT 1
   ) prior ON true
   LEFT JOIN LATERAL (
     SELECT jsonb_build_object('code',event.kind,'attempt',event.entity,'recorded_at',event.created) AS summary
     FROM outbox event
     WHERE event.entity=CASE WHEN t.state='failed' THEN COALESCE(a.id,prior.id)
                             WHEN t.state IN ('accepted','completed_uncollected') THEN a.id END
       AND CASE t.state
         WHEN 'failed' THEN event.kind IN ('attempt.fenced','result.lost')
         WHEN 'accepted' THEN event.kind='result.copy_lost'
         WHEN 'completed_uncollected' THEN event.kind='result.pickup_expired'
         ELSE false END
     ORDER BY event.created DESC,event.id DESC LIMIT 1
   ) issue ON true
   LEFT JOIN nodes n ON n.id=a.node
)
SELECT jsonb_build_object('created',j.created,'deadline',j.deadline,'cancelled',j.cancelled,
   'occurrence',j.occurrence,'label',names.label,'custom_label',names.custom_label,
     'scheduled_run',CASE WHEN origin.id IS NOT NULL THEN jsonb_build_object(
       'schedule_id',origin.id,'label',origin.label,'scheduled_for',occ.scheduled_for,
       'revision',occ.revision,'timing_snapshot',occ.timing_snapshot,'utc_offset_seconds',occ.utc_offset_seconds
     ) END,
    'copy_source',CASE WHEN j.source_job IS NOT NULL THEN jsonb_build_object(
      'job',j.source_job,'label',original_name.label,
      'selection',CASE WHEN j.source_shards IS NULL THEN 'all' ELSE 'missed' END
    ) END,
     'recent_copies',copies.items,'more_copies',copies.has_more,
   'task_count',jsonb_array_length(j.task_inputs),
  'task_states',task_totals.states,'ready_to_collect',task_totals.ready,
  'recovering_tasks',task_totals.recovering,
  'first_start_deadline',task_totals.first_start_deadline,
        'first_pickup_deadline',task_totals.first_pickup_deadline,'pending_reason',j.pending_reason,
 'pending_reason_code',j.pending_reason_code,'pending_reason_since',j.pending_reason_since,
 'pending_funding',j.pending_funding,
     'can_run_missed',NOT j.cancelled AND stops.requested=0 AND stops.unconfirmed=0
         AND task_totals.states ?| ARRAY['expired','failed','completed_uncollected']
         AND task_totals.states - ARRAY['accepted','expired','failed','completed_uncollected','cancelled','terminated']='{}'::jsonb,
   'cancellation',jsonb_build_object(
       'can_request',$8::boolean AND NOT j.cancelled AND task_totals.states ?| ARRAY['queued','leased','awaiting_delivery'],
       'awaiting_provider',stops.requested,
       'unconfirmed',stops.unconfirmed
   ),
   'definition',j.definition) AS detail,
       ARRAY(SELECT detail FROM task_page ORDER BY shard) AS tasks
 FROM job_scope j
 JOIN occurrences occ ON occ.id=j.occurrence
 LEFT JOIN schedules origin ON origin.id=occ.schedule_id AND origin.tenant=j.tenant
 LEFT JOIN consumer_job_names names ON names.job=j.id AND names.tenant=j.tenant
 LEFT JOIN consumer_job_names original_name ON original_name.job=j.source_job AND original_name.tenant=j.tenant
 CROSS JOIN LATERAL (
   SELECT COALESCE(jsonb_agg(jsonb_build_object(
     'job',recent.id,'label',recent_name.label,'created',recent.created,
     'selection',CASE WHEN recent.missed THEN 'missed' ELSE 'all' END,
     'task_count',recent.task_count,
     'state',CASE
       WHEN recent.cancelled THEN 'cancellation_recorded'
       WHEN EXISTS (SELECT 1 FROM tasks t WHERE t.job=recent.id AND t.state='leased') THEN 'in_progress'
       WHEN EXISTS (SELECT 1 FROM tasks t WHERE t.job=recent.id AND t.state='queued') THEN 'queued'
       WHEN EXISTS (SELECT 1 FROM tasks t WHERE t.job=recent.id AND t.state='awaiting_delivery') THEN 'awaiting_output'
       WHEN EXISTS (SELECT 1 FROM tasks t WHERE t.job=recent.id AND t.state IN ('failed','expired','completed_uncollected')) THEN 'needs_attention'
       ELSE 'finished'
     END
   ) ORDER BY recent.created DESC,recent.id DESC) FILTER (WHERE recent.position<=5),'[]'::jsonb) AS items,
   count(*)>5 AS has_more
   FROM (
     SELECT child.id,child.created,child.cancelled,link.source_shards IS NOT NULL AS missed,
       jsonb_array_length(child.definition->'tasks') AS task_count,
       row_number() OVER (ORDER BY child.created DESC,child.id DESC) AS position
     FROM job_copy_sources link JOIN jobs child ON child.id=link.job AND child.tenant=j.tenant
     WHERE link.source_job=j.id
     ORDER BY child.created DESC,child.id DESC LIMIT 6
   ) recent
   LEFT JOIN consumer_job_names recent_name
     ON recent.position<=5 AND recent_name.job=recent.id AND recent_name.tenant=j.tenant
 ) copies
 CROSS JOIN LATERAL (
  SELECT COALESCE(jsonb_object_agg(state,count),'{}'::jsonb) AS states,
    COALESCE(sum(ready),0)::bigint AS ready,min(first_pickup_deadline) AS first_pickup_deadline,
    COALESCE(sum(recovering),0)::bigint AS recovering,
            min(first_start_deadline) AS first_start_deadline
  FROM (
    SELECT p.task_state AS state,count(*),count(*) FILTER (WHERE p.ready_to_collect) AS ready,
      count(*) FILTER (WHERE p.stage='recovering') AS recovering,
      min(p.pickup_deadline) FILTER (WHERE p.ready_to_collect) AS first_pickup_deadline,
              min(p.start_deadline) AS first_start_deadline
    FROM task_live_progress p WHERE p.job=j.id GROUP BY p.task_state
  ) totals
 ) task_totals
 CROSS JOIN LATERAL (
   SELECT count(*) FILTER (WHERE a.state='cancel_requested') AS requested,
          count(*) FILTER (WHERE a.state='termination_unconfirmed') AS unconfirmed
   FROM attempts a JOIN tasks t ON t.id=a.task
   WHERE t.job=j.id AND a.state IN ('cancel_requested','termination_unconfirmed')
 ) stops;
