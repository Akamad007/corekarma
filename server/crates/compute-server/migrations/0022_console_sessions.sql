CREATE TABLE console_sessions (
    digest text PRIMARY KEY,
    credential text NOT NULL REFERENCES tokens(digest) ON DELETE CASCADE,
    account uuid NOT NULL REFERENCES accounts,
    scope text NOT NULL CHECK (scope IN ('consumer','audit')),
    expires timestamptz NOT NULL
);
CREATE INDEX console_sessions_credential ON console_sessions(credential);
CREATE INDEX console_sessions_expiry ON console_sessions(expires);

CREATE INDEX console_sessions_account ON console_sessions(account);
CREATE FUNCTION drop_disabled_console_sessions() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM console_sessions WHERE account=NEW.id;
    RETURN NEW;
END $$;
CREATE TRIGGER console_account_disabled AFTER UPDATE OF disabled ON accounts
    FOR EACH ROW WHEN (NEW.disabled AND NOT OLD.disabled) EXECUTE FUNCTION drop_disabled_console_sessions();

CREATE FUNCTION drop_changed_console_sessions() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM console_sessions WHERE credential=OLD.digest;
    RETURN NEW;
END $$;
CREATE TRIGGER console_token_changed AFTER UPDATE OF consumed,scope,account ON tokens
    FOR EACH ROW WHEN (NEW.consumed OR NEW.scope<>OLD.scope OR NEW.account<>OLD.account)
    EXECUTE FUNCTION drop_changed_console_sessions();
