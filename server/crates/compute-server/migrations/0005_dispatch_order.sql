ALTER TABLE accounts ADD COLUMN last_dispatch timestamptz;
ALTER TABLE jobs ADD COLUMN last_considered timestamptz;
ALTER TABLE jobs ADD COLUMN pending_reason text;
CREATE INDEX job_fairness ON jobs(last_considered NULLS FIRST,created) WHERE NOT cancelled;
