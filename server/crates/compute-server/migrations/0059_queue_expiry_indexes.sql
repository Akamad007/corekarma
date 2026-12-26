CREATE INDEX jobs_by_start_deadline ON jobs(deadline, id);
CREATE INDEX queued_retry_deadlines ON tasks(retry_until, id)
    WHERE state = 'queued' AND retry_until IS NOT NULL;
