-- Existing browser sessions never inherit the database workspace.
ALTER TABLE console_sessions ADD COLUMN admin_database boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT database_admin_password_only CHECK (
        NOT admin_database OR (scope='admin' AND password_account IS NOT NULL AND credential IS NULL)
    );
