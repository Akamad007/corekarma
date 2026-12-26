CREATE TABLE transfer_grants (
    id uuid PRIMARY KEY, attempt uuid NOT NULL REFERENCES attempts, issued_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    kind text NOT NULL CHECK(kind IN ('input','encrypted_result')), permit jsonb NOT NULL
);
CREATE INDEX transfer_attempt ON transfer_grants(attempt,issued_at,id);
CREATE TABLE transfer_receipts (
    transfer uuid PRIMARY KEY REFERENCES transfer_grants, observed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    source_proof jsonb NOT NULL, receiver_proof jsonb NOT NULL
);
CREATE TRIGGER immutable_grants BEFORE UPDATE OR DELETE ON transfer_grants FOR EACH ROW EXECUTE FUNCTION immutable_rows();
CREATE TRIGGER immutable_receipts BEFORE UPDATE OR DELETE ON transfer_receipts FOR EACH ROW EXECUTE FUNCTION immutable_rows();
CREATE TABLE attempt_evidence (
    attempt uuid REFERENCES attempts, kind text CHECK(kind IN ('dispatch','execution','validation')),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(), evidence jsonb NOT NULL, PRIMARY KEY(attempt,kind)
);
CREATE TRIGGER immutable_evidence BEFORE UPDATE OR DELETE ON attempt_evidence FOR EACH ROW EXECUTE FUNCTION immutable_rows();

CREATE INDEX audit_entity_time ON outbox(entity,created);
CREATE TABLE consumer_peer_health (
 tenant uuid REFERENCES accounts, peer text NOT NULL, last_seen timestamptz NOT NULL,
 PRIMARY KEY(tenant,peer)
);

CREATE TABLE transfer_source_reports (
 transfer uuid PRIMARY KEY REFERENCES transfer_grants, observed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 proof jsonb NOT NULL
);
CREATE TRIGGER immutable_source_reports BEFORE UPDATE OR DELETE ON transfer_source_reports FOR EACH ROW EXECUTE FUNCTION immutable_rows();

CREATE TABLE validation_rejections (
 transfer uuid PRIMARY KEY REFERENCES transfer_receipts, observed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 proof jsonb NOT NULL
);
CREATE TRIGGER immutable_rejections BEFORE UPDATE OR DELETE ON validation_rejections FOR EACH ROW EXECUTE FUNCTION immutable_rows();
