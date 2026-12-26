ALTER TABLE accounts ADD COLUMN password_generation bigint NOT NULL DEFAULT 0;

ALTER TABLE tokens ADD COLUMN password_generation bigint;
ALTER TABLE tokens ADD CONSTRAINT tokens_password_scope
    CHECK (password_generation IS NULL OR scope = 'consumer');
