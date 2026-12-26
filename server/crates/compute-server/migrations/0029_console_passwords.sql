CREATE TABLE console_passwords (
 account uuid PRIMARY KEY REFERENCES accounts,
 verifier text NOT NULL,
 scope text NOT NULL CHECK (scope IN ('consumer','admin')),
 window_started timestamptz NOT NULL DEFAULT statement_timestamp(),
 attempts integer NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 12)
);

ALTER TABLE console_sessions ALTER COLUMN credential DROP NOT NULL;
ALTER TABLE console_sessions ADD COLUMN password_account uuid REFERENCES console_passwords(account) ON DELETE CASCADE;
ALTER TABLE console_sessions DROP CONSTRAINT console_sessions_scope_check;
ALTER TABLE console_sessions ADD CONSTRAINT console_sessions_authentication CHECK (
 (credential IS NOT NULL AND password_account IS NULL AND scope IN ('consumer','audit')) OR
 (credential IS NULL AND password_account IS NOT NULL AND password_account=account AND scope IN ('consumer','admin'))
);
CREATE INDEX console_sessions_password ON console_sessions(password_account) WHERE password_account IS NOT NULL;
