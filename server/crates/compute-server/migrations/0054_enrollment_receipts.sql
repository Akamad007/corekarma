CREATE TABLE enrollment_receipts (
  token_digest text PRIMARY KEY REFERENCES tokens(digest) ON DELETE CASCADE,
  request_sha256 text NOT NULL CHECK (request_sha256 ~ '^[0-9a-f]{64}$'),
  node_id uuid NOT NULL UNIQUE REFERENCES nodes(id) ON DELETE CASCADE,
  certificate_fingerprint text NOT NULL,
  certificate text NOT NULL,
  dispatch_public text NOT NULL
);
