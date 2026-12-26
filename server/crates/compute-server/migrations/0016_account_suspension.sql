-- A committed suspension permanently withdraws execution permission for each
-- live attempt, including private owner work which has no financial hold.
CREATE FUNCTION stop_account_attempts(subject uuid, reason text) RETURNS void
LANGUAGE sql AS $$
    WITH stopped AS (
        UPDATE attempts a SET state='cancel_requested'
        FROM tasks t JOIN jobs j ON j.id=t.job, nodes n
        WHERE t.id=a.task AND n.id=a.node AND subject IN (j.tenant,n.owner_id)
          AND a.state IN ('leased','started')
        RETURNING a.id
    )
    INSERT INTO outbox(kind,entity,data)
    SELECT 'attempt.account_disabled', id, jsonb_build_object('account',subject,'source',reason)
    FROM stopped;
$$;

CREATE FUNCTION record_account_access() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO outbox(kind,entity,data)
    VALUES (CASE WHEN NEW.disabled THEN 'account.disabled' ELSE 'account.enabled' END,
            NEW.id, jsonb_build_object('database_role', current_user));
    IF NEW.disabled THEN
        PERFORM stop_account_attempts(NEW.id,'account_change');
    END IF;
    RETURN NULL;
END $$;

CREATE TRIGGER account_access_changed AFTER UPDATE OF disabled ON accounts
FOR EACH ROW WHEN (OLD.disabled IS DISTINCT FROM NEW.disabled)
EXECUTE FUNCTION record_account_access();

SELECT stop_account_attempts(id,'migration') FROM accounts WHERE disabled;
