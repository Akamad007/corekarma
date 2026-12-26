CREATE TABLE admission_limits (
    tenant uuid PRIMARY KEY REFERENCES accounts,
    outstanding_tasks integer NOT NULL DEFAULT 10000 CHECK (outstanding_tasks BETWEEN 1 AND 1000000),
    schedules integer NOT NULL DEFAULT 128 CHECK (schedules BETWEEN 1 AND 10000)
);
CREATE INDEX jobs_by_tenant ON jobs(tenant,id);
CREATE INDEX schedules_by_tenant ON schedules(tenant);
CREATE TABLE submissions (
    tenant uuid REFERENCES accounts, request_id uuid NOT NULL, request_hash text NOT NULL,
    response jsonb NOT NULL, PRIMARY KEY(tenant,request_id)
);
