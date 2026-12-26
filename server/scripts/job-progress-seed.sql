-- Insert before upgrading the live detail view. Keep one foreign job in the selection.
INSERT INTO accounts(id,name) VALUES (md5('one')::uuid,'One'), (md5('two')::uuid,'Two');
INSERT INTO nodes(id,owner_id,fingerprint,peer,last_seen)
VALUES (md5('node')::uuid,md5('one')::uuid,repeat('a',64),'{}',now()+interval '1 hour');
INSERT INTO occurrences(id,scheduled_for,revision,status)
SELECT md5('occ'||i)::uuid, now(), 1, 'eligible' FROM generate_series(1,201) i;
INSERT INTO jobs(id,tenant,occurrence,definition,created,deadline,label,cancelled)
SELECT md5('job'||i)::uuid, md5(CASE WHEN i=201 THEN 'two' ELSE 'one' END)::uuid,
       md5('occ'||i)::uuid, jsonb_build_object('template','line-stats','tasks',
            CASE WHEN i=1 THEN '[1,2,3,4,5,6]'::jsonb ELSE '[1]'::jsonb END),
       now()-i*interval '1 minute', now()+interval '1 hour',
       CASE i WHEN 1 THEN 'Mixed stages' WHEN 201 THEN 'Other customer' END, i=2
FROM generate_series(1,201) i;
INSERT INTO tasks(id,job,shard,state,fence,output_sha,retry_until)
SELECT gen_random_uuid(),id,shard,
       CASE shard WHEN 1 THEN 'leased' WHEN 2 THEN 'awaiting_delivery'
            WHEN 3 THEN 'accepted' WHEN 4 THEN 'failed' ELSE 'queued' END,
       2, CASE WHEN shard=2 THEN repeat('a',64) END,
       CASE WHEN shard=5 THEN now()+interval '1 minute' END
FROM jobs CROSS JOIN LATERAL generate_series(0,jsonb_array_length(definition->'tasks')-1) shard;
INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,result_until)
SELECT gen_random_uuid(),md5('node')::uuid,t.id,f,'{}',
       CASE WHEN f=1 THEN 'recovering' WHEN shard=1 THEN 'started' ELSE 'awaiting_delivery' END,
       now()+interval '1 hour',now()+interval '1 hour',now()+interval '1 day'
FROM tasks t CROSS JOIN generate_series(1,2) f WHERE shard IN (1,2);
CREATE TEMP TABLE before_upgrade AS SELECT * FROM consumer_job_live_details;
