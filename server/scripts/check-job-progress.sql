SET LOCAL jit = off;
SELECT md5('one')::uuid AS owner, array_agg(id) AS selection FROM jobs
WHERE id<>md5('job200')::uuid \gset
CREATE TEMP TABLE batch AS EXECUTE progress(:'owner',:'selection');
CREATE TEMP TABLE live(id,detail) AS EXECUTE history(:'owner',NULL,NULL,'MiXeD',NULL,false,101,true);
CREATE TEMP TABLE raw(id,detail) AS EXECUTE history(:'owner',NULL,NULL,NULL,NULL,false,100,false);
CREATE TEMP TABLE foreign_match AS EXECUTE history(:'owner',NULL,NULL,'Other customer',NULL,false,101,true);
SET LOCAL plan_cache_mode = force_generic_plan;
CREATE TEMP TABLE ready(id,detail) AS EXECUTE history(:'owner',NULL,NULL,NULL,'ready',true,101,true);
DO $check$
BEGIN
    IF EXISTS (
        (TABLE before_upgrade EXCEPT ALL TABLE consumer_job_live_details)
        UNION ALL
        (TABLE consumer_job_live_details EXCEPT ALL TABLE before_upgrade)
    ) THEN RAISE EXCEPTION 'Upgrade changed existing live progress'; END IF;
    IF (SELECT count(*) FROM batch) <> 199 OR EXISTS (TABLE foreign_match)
       OR EXISTS (SELECT FROM batch WHERE detail->>'job' IN (md5('job201')::uuid::text,md5('job200')::uuid::text))
    THEN RAISE EXCEPTION 'Job selection or account filter failed'; END IF;
    IF (SELECT count(*) FROM live) <> 1
       OR (SELECT detail FROM live) IS DISTINCT FROM (SELECT detail FROM ready)
       OR NOT EXISTS (
           SELECT FROM live WHERE id=md5('job1')::uuid
           AND detail->'task_states'='{"queued":2,"started":1,"awaiting_delivery":1,"failed":1,"accepted":1}'
           AND detail->'ready_to_collect'='1'
           AND (detail->>'first_start_deadline')::timestamptz=now()+interval '1 minute'
       )
    THEN RAISE EXCEPTION 'Live history, search, retry or pickup changed'; END IF;
    IF (SELECT count(*) FROM raw) <> 100 OR NOT EXISTS (
        SELECT FROM raw WHERE id=md5('job1')::uuid
        AND detail#>>'{task_states,leased}'='1' AND detail->'ready_to_collect'='null'
        AND (detail->>'first_start_deadline')::timestamptz=now()+interval '1 minute'
    ) OR NOT EXISTS (
        SELECT FROM raw WHERE id=md5('job2')::uuid AND detail->'first_start_deadline'='null'
    ) THEN RAISE EXCEPTION 'Raw listing changed'; END IF;
END
$check$;

-- Shard 0 must move off its original node. Shard 5 has its own retry
-- deadline, so it stays eligible after the initial start window closes.
SELECT md5('job1')::uuid AS job, md5('node')::uuid AS node \gset
UPDATE tasks SET avoid_node=:'node' WHERE job=:'job' AND shard=0;
CREATE TEMP TABLE relocated AS EXECUTE claim_task(:'job', :'node', '{}', '{}');
UPDATE jobs SET deadline=now() WHERE id=:'job';
CREATE TEMP TABLE retry AS EXECUTE claim_task(:'job', md5('standby')::uuid, '{}', '{}');
UPDATE tasks SET retry_until=now() WHERE job=:'job' AND shard=5;
CREATE TEMP TABLE expired AS EXECUTE claim_task(:'job', :'node', '{}', '{}');
DO $check$
BEGIN
    IF NOT EXISTS (
        SELECT FROM relocated r JOIN tasks t ON t.id=r.id
        WHERE t.job=md5('job1')::uuid AND t.shard=5 AND r.shard=t.shard AND r.fence=t.fence
          AND r.retry_until=now()+interval '1 minute' AND r.task_count=6
          AND r.definition='{"template":"line-stats","tasks":[6]}'::jsonb
    ) OR (SELECT count(*) FROM relocated) <> 1
      OR EXISTS (TABLE retry EXCEPT ALL TABLE relocated)
      OR EXISTS (TABLE relocated EXCEPT ALL TABLE retry)
      OR EXISTS (TABLE expired) THEN
        RAISE EXCEPTION 'Task claim changed the shard, fence, retry window or job constraints';
    END IF;
END
$check$;
ROLLBACK;
\echo PASS progress upgrade, 200 selected jobs, label isolation, live and raw history, task claim
