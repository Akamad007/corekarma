CREATE TABLE transfer_admissions (
    transfer uuid PRIMARY KEY REFERENCES transfer_grants,
    observed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    proof jsonb NOT NULL
);
CREATE TRIGGER immutable_admissions BEFORE UPDATE OR DELETE ON transfer_admissions
    FOR EACH ROW EXECUTE FUNCTION immutable_rows();
