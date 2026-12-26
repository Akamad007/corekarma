-- Legacy object-store rows have no peer source and cannot authorize a transfer.
ALTER TABLE artifacts ADD COLUMN peer jsonb;
ALTER TABLE artifacts ADD COLUMN recipient text;
ALTER TABLE nodes ADD COLUMN peer jsonb;
ALTER TABLE attempts ADD COLUMN result_until timestamptz;
ALTER TABLE tasks ADD COLUMN delivery_receipt jsonb;
CREATE INDEX waiting_delivery ON attempts(result_until) WHERE state='awaiting_delivery';
