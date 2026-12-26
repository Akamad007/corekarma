-- Public handles are independent of cookies, credential digests and tab bindings.
-- Preserve the original expiry. Pre-upgrade sign-in times are unknown.
ALTER TABLE console_sessions
    ADD COLUMN management_id uuid,
    ADD COLUMN issued_at timestamptz;
ALTER TABLE console_sessions
    ALTER COLUMN management_id SET DEFAULT gen_random_uuid(),
    ALTER COLUMN issued_at SET DEFAULT clock_timestamp();
UPDATE console_sessions SET management_id = gen_random_uuid()
WHERE expires > statement_timestamp();
CREATE UNIQUE INDEX console_sessions_management_id ON console_sessions(management_id)
    WHERE management_id IS NOT NULL;
