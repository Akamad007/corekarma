-- Operator pins each admitted supervisor's public key separately from mTLS enrollment.
ALTER TABLE nodes ADD COLUMN execution_key text UNIQUE CHECK (execution_key ~ '^[0-9a-f]{64}$');
ALTER TABLE attempts ADD COLUMN started_at timestamptz, ADD COLUMN execution_proof jsonb;
