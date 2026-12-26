WITH owned_machine AS (
     SELECT id,label FROM nodes WHERE id=$11 AND owner_id=$1
 ), visible AS NOT MATERIALIZED (
  SELECT a.id,a.expires,j.id AS job,'consumer' AS role,a.receipt,a.manifest,a.state,a.node,
         a.started_at,a.result_available_at,COALESCE(a.receipt->>'cpu_us',f.cpu_us::text)::bigint AS cpu_us,f.attempt AS overflow
     FROM jobs j JOIN tasks t ON t.job=j.id JOIN attempts a ON a.task=t.id
     LEFT JOIN gpu_memory_failures f ON f.attempt=a.id
     WHERE j.tenant=$1 AND ($4::uuid IS NULL OR j.id=$4)
       AND ($5::text IS NULL OR $5='consumer')
       AND ($11::uuid IS NULL OR a.node=(SELECT id FROM owned_machine))
     UNION ALL
  SELECT a.id,a.expires,t.job,'provider',a.receipt,a.manifest,a.state,a.node,
         a.started_at,a.result_available_at,COALESCE(a.receipt->>'cpu_us',f.cpu_us::text)::bigint AS cpu_us,f.attempt AS overflow
     FROM nodes n JOIN attempts a ON a.node=n.id JOIN tasks t ON t.id=a.task
     JOIN jobs j ON j.id=t.job
     LEFT JOIN gpu_memory_failures f ON f.attempt=a.id
     WHERE n.owner_id=$1 AND j.tenant<>$1 AND ($4::uuid IS NULL OR t.job=$4)
       AND ($5::text IS NULL OR $5='provider')
       AND ($11::uuid IS NULL OR n.id=$11)
 ), filtered AS NOT MATERIALIZED (
     SELECT * FROM visible a
     WHERE (a.receipt IS NOT NULL OR a.overflow IS NOT NULL OR ($3 AND EXISTS(SELECT 1 FROM holds h WHERE h.attempt=a.id)))
       AND ($6::text IS NULL OR a.manifest#>>'{quote,asset}'=$6)
       AND ($7::date IS NULL OR (a.manifest->>'issued')::timestamptz >= ($7::date::timestamp AT TIME ZONE 'UTC'))
       AND ($8::date IS NULL OR (a.manifest->>'issued')::timestamptz < (($8::date+1)::timestamp AT TIME ZONE 'UTC'))
       AND (
         $10::text IS NULL OR strpos(a.job::text, lower($10)) > 0
         OR (a.role='consumer' AND EXISTS (
           SELECT 1 FROM consumer_job_names n
           WHERE n.tenant=$1 AND n.job=a.job AND strpos(lower(n.label), lower($10)) > 0
         ))
       )
 ), anchor AS (
     SELECT expires,id FROM filtered WHERE id=$2
 ), page AS (
     SELECT * FROM filtered
     WHERE $2::uuid IS NULL OR (expires,id)<(SELECT expires,id FROM anchor)
     ORDER BY expires DESC,id DESC LIMIT $9
 )
 SELECT $2::uuid IS NULL OR EXISTS(SELECT 1 FROM anchor),
   COALESCE((SELECT jsonb_agg(jsonb_build_object(
     'attempt',a.id,'job',a.job,'job_label',n.label,'cpu_us',a.cpu_us,'gpu_usage',a.receipt->'gpu','gpu_memory_failure',gpu_memory_failure_detail(a.overflow),'tariff',a.manifest->'quote','credit_share',a.manifest->'credit_share',
     'machine_id',m.id,'machine_label',m.label,
     'charge',COALESCE(h.charged,0),'charge_base_units',COALESCE(h.charged,0)::text,
     'hold_state',h.state,'reserved_base_units',h.maximum::text,
     'released_base_units',CASE WHEN h.state IN ('settled','released') THEN (h.maximum-h.charged)::text END,
        'cpu_carry_in',(s.evidence->>'payload')::jsonb->>'carry_in',
        'cpu_carry_out',(s.evidence->>'payload')::jsonb->>'carry_out',
     'role',a.role,'state',a.state,'issued',a.manifest->'issued',
     'started_at',a.started_at,'result_available_at',a.result_available_at,
     'workload',a.manifest#>>'{template,kind}','resources',a.manifest->'resources')
     ORDER BY a.expires DESC,a.id DESC)
     FROM page a LEFT JOIN holds h ON h.attempt=a.id
    LEFT JOIN attempt_evidence s ON s.attempt=a.id AND s.kind='cpu-settlement'
        AND h.state='settled' AND h.asset='contribution'
    LEFT JOIN consumer_job_names n ON a.role='consumer' AND n.tenant=$1 AND n.job=a.job
    LEFT JOIN nodes m ON m.id=a.node AND m.owner_id=$1),'[]'::jsonb),
   (SELECT jsonb_build_object('id',id,'label',label) FROM owned_machine),
   CASE WHEN $12::boolean AND EXISTS(SELECT 1 FROM owned_machine) THEN (
     SELECT jsonb_build_object(
       'entries',count(*),
       'cpu_reported',count(f.cpu_us),
       'cpu_us',sum(f.cpu_us)::text,
       'settled_earnings',COALESCE((
         SELECT jsonb_agg(jsonb_build_object(
           'asset',CASE h.asset WHEN 'purchased-usd' THEN 'provider-payable-usd' ELSE h.asset END,
           'base_units',sum_charged
         ) ORDER BY h.asset)
         FROM (
           SELECT hold.asset,sum(hold.charged)::text AS sum_charged
           FROM filtered earning JOIN holds hold ON hold.attempt=earning.id
           WHERE earning.role='provider' AND hold.state='settled'
           GROUP BY hold.asset
         ) h
       ),'[]'::jsonb)
     )
     FROM filtered f
   ) END
