ALTER TABLE tokens DROP CONSTRAINT tokens_scope_check;
ALTER TABLE tokens ADD CHECK (scope IN ('consumer','consumer_read','catalog','enroll','metrics','audit'));
ALTER TABLE tokens DROP CONSTRAINT tokens_password_scope;
ALTER TABLE tokens ADD CONSTRAINT tokens_password_scope
    CHECK (password_generation IS NULL OR scope IN ('consumer','consumer_read'));

DROP INDEX tokens_consumer_quota;
CREATE INDEX tokens_consumer_quota ON tokens (account, expires)
    WHERE scope IN ('consumer','consumer_read') AND NOT consumed;
