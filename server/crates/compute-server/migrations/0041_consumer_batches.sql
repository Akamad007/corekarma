CREATE TABLE consumer_batches (
    tenant uuid NOT NULL REFERENCES accounts,
    id uuid NOT NULL,
    name text,
    manifest_sha256 text NOT NULL CHECK (manifest_sha256 ~ '^[0-9a-f]{64}$'),
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    PRIMARY KEY (tenant, id),
    CHECK (name IS NULL OR char_length(name) BETWEEN 1 AND 80)
);

CREATE INDEX consumer_batches_created
    ON consumer_batches (tenant, created_at DESC, id DESC);

CREATE TABLE consumer_batch_requests (
    tenant uuid NOT NULL,
    batch_id uuid NOT NULL,
    position smallint NOT NULL CHECK (position BETWEEN 1 AND 200),
    request_id uuid NOT NULL,
    request_hash text CHECK (request_hash ~ '^[0-9a-f]{64}$'),
    PRIMARY KEY (tenant, batch_id, position),
    UNIQUE (tenant, batch_id, request_id),
    FOREIGN KEY (tenant, batch_id) REFERENCES consumer_batches (tenant, id) ON DELETE CASCADE
);
