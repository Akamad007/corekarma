CREATE TABLE accounts (
 id uuid PRIMARY KEY, name text NOT NULL UNIQUE, disabled boolean NOT NULL DEFAULT false
);
CREATE TABLE tokens (
 digest text PRIMARY KEY, account uuid NOT NULL REFERENCES accounts, scope text NOT NULL CHECK(scope IN ('consumer','catalog','enroll')), expires timestamptz NOT NULL, consumed boolean NOT NULL DEFAULT false
);
CREATE TABLE nodes (
 id uuid PRIMARY KEY, owner_id uuid NOT NULL REFERENCES accounts, fingerprint text NOT NULL UNIQUE,
 revoked boolean NOT NULL DEFAULT false, draining boolean NOT NULL DEFAULT false, last_seen timestamptz, inventory jsonb
);
CREATE TABLE catalog (
 name text NOT NULL, version integer NOT NULL, review jsonb NOT NULL, revoked boolean NOT NULL DEFAULT false,
 PRIMARY KEY(name,version)
);
CREATE TABLE artifacts (
 tenant uuid NOT NULL REFERENCES accounts, sha text NOT NULL, bytes integer NOT NULL CHECK(bytes BETWEEN 0 AND 8388608), PRIMARY KEY(tenant,sha)
);
CREATE TABLE schedules (
 id uuid PRIMARY KEY, tenant uuid NOT NULL REFERENCES accounts, definition jsonb NOT NULL, timing jsonb NOT NULL,
 next_at timestamptz, paused boolean NOT NULL DEFAULT false, revision bigint NOT NULL DEFAULT 1
);
CREATE TABLE occurrences (
 id uuid PRIMARY KEY, schedule_id uuid REFERENCES schedules, scheduled_for timestamptz NOT NULL, revision bigint NOT NULL,
 status text NOT NULL, UNIQUE(schedule_id,scheduled_for)
);
CREATE TABLE jobs (
 id uuid PRIMARY KEY, tenant uuid NOT NULL REFERENCES accounts, occurrence uuid UNIQUE NOT NULL REFERENCES occurrences,
 definition jsonb NOT NULL, created timestamptz NOT NULL DEFAULT now(), deadline timestamptz NOT NULL, cancelled boolean NOT NULL DEFAULT false
);
CREATE TABLE tasks (
 id uuid PRIMARY KEY, job uuid NOT NULL REFERENCES jobs, shard integer NOT NULL, state text NOT NULL DEFAULT 'queued',
 fence bigint NOT NULL DEFAULT 0, accepted uuid, output_sha text, UNIQUE(job,shard)
);
CREATE TABLE attempts (
 id uuid PRIMARY KEY,node uuid NOT NULL REFERENCES nodes,task uuid NOT NULL REFERENCES tasks,fence bigint NOT NULL,
 manifest jsonb NOT NULL, state text NOT NULL,expires timestamptz NOT NULL,receipt jsonb,
 UNIQUE(task,fence)
);
CREATE INDEX ready_tasks ON tasks(job,shard) WHERE state='queued';
CREATE INDEX node_attempts ON attempts(node,state);
CREATE TABLE outbox (
 id bigserial PRIMARY KEY, kind text NOT NULL, entity uuid NOT NULL, data jsonb NOT NULL, created timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE journals (
 id uuid PRIMARY KEY, business_key text UNIQUE NOT NULL, asset text NOT NULL, created timestamptz NOT NULL DEFAULT now()
);
-- Each row represents a balanced debit and credit of the same integer amount and asset.
CREATE TABLE transfers (
 journal uuid PRIMARY KEY REFERENCES journals, debit uuid NOT NULL REFERENCES accounts, credit uuid NOT NULL REFERENCES accounts,
 amount bigint NOT NULL CHECK(amount>0), CHECK(debit<>credit)
);
CREATE FUNCTION immutable_rows() RETURNS trigger LANGUAGE plpgsql AS $$
 BEGIN RAISE EXCEPTION 'append-only table'; END $$;
CREATE TRIGGER immutable_journals BEFORE UPDATE OR DELETE ON journals FOR EACH ROW EXECUTE FUNCTION immutable_rows();
CREATE TRIGGER immutable_transfers BEFORE UPDATE OR DELETE ON transfers FOR EACH ROW EXECUTE FUNCTION immutable_rows();
CREATE TRIGGER immutable_audit BEFORE UPDATE OR DELETE ON outbox FOR EACH ROW EXECUTE FUNCTION immutable_rows();
