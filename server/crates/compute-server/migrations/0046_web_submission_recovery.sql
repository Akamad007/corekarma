CREATE TABLE web_submission_recovery (
    tenant uuid PRIMARY KEY REFERENCES accounts(id),
    request_id uuid NOT NULL,
    request_hash text NOT NULL CHECK (request_hash ~ '^[0-9a-f]{64}$')
);
