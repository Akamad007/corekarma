-- Use the same effective deadline for candidate selection and batch ordering.
CREATE INDEX attempt_lease_expiry ON attempts (LEAST(expires, recover_until), id)
    WHERE state IN ('leased', 'started', 'cancel_requested', 'recovering');
DROP INDEX recovery_deadlines;

CREATE OR REPLACE FUNCTION expire_disconnected() RETURNS integer LANGUAGE plpgsql AS $$
DECLARE rec record; changed integer := 0;
BEGIN
 FOR rec IN SELECT a.id,a.node,a.task,a.fence,a.state AS prior_state,t.relocations,j.cancelled,j.definition
   FROM attempts a JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job
   WHERE a.state IN ('leased','started','cancel_requested','recovering')
     AND LEAST(a.expires,a.recover_until)<=statement_timestamp()
     AND t.fence=a.fence AND t.state='leased'
   ORDER BY LEAST(a.expires,a.recover_until),a.id LIMIT 128 FOR UPDATE OF a,t,j SKIP LOCKED
 LOOP
   UPDATE attempts SET state=CASE WHEN rec.prior_state='recovering' THEN 'terminated' ELSE 'termination_unconfirmed' END WHERE id=rec.id;
   UPDATE tasks SET fence=fence+1, avoid_node=rec.node, relocations=relocations+1,
     retry_until=clock_timestamp()+make_interval(secs=>(rec.definition->>'max_start_delay_s')::int),
     state=CASE WHEN rec.cancelled THEN 'cancelled' WHEN rec.relocations < 1+(rec.definition->>'retries')::int THEN 'queued' ELSE 'failed' END
     WHERE id=rec.task AND accepted IS NULL;
   INSERT INTO outbox(kind,entity,data) VALUES('attempt.fenced',rec.id,jsonb_build_object('task',rec.task,'old_fence',rec.fence,'termination',CASE WHEN rec.prior_state='recovering' THEN 'confirmed' ELSE 'unconfirmed' END));
   changed:=changed+1;
 END LOOP;
 RETURN changed;
END $$;
