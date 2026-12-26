ALTER TABLE payment_events ADD COLUMN tries integer NOT NULL DEFAULT 0, ADD COLUMN next_check timestamptz NOT NULL DEFAULT now(), ADD COLUMN review_reason text;
ALTER TABLE payment_operations ADD COLUMN tries integer NOT NULL DEFAULT 0, ADD COLUMN next_check timestamptz NOT NULL DEFAULT now(), ADD COLUMN review_reason text;
CREATE INDEX payment_events_due ON payment_events(next_check,received) WHERE state='received';
CREATE INDEX payment_operations_due ON payment_operations(next_check,created) WHERE state IN ('requested','submitted');
ALTER TABLE tokens DROP CONSTRAINT tokens_scope_check;
ALTER TABLE tokens ADD CHECK (scope IN ('consumer','catalog','enroll','metrics'));
CREATE TABLE node_rotation (
 node uuid PRIMARY KEY REFERENCES nodes, old_fingerprint text UNIQUE NOT NULL,
 new_fingerprint text NOT NULL, csr_digest text NOT NULL, certificate text NOT NULL
);
