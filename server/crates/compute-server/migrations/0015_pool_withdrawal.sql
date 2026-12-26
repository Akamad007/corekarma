-- Live attempts hold a row for exactly one consumer and one provider.
CREATE INDEX holds_active_consumer ON holds(consumer) WHERE state='held';
CREATE INDEX holds_active_provider ON holds(provider) WHERE state='held';

CREATE FUNCTION record_pool_membership() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'UPDATE' AND OLD IS NOT DISTINCT FROM NEW THEN
        RETURN NULL;
    END IF;
    IF TG_OP IN ('DELETE','UPDATE') THEN
        INSERT INTO outbox(kind,entity,data)
        VALUES ('pool.member_removed', OLD.account, jsonb_build_object('pool', OLD.pool));

        -- The claim holds both membership keys through commit. After this delete
        -- acquires its lock, every earlier successful claim is visible here.
        WITH stopped AS (
            UPDATE attempts a SET state='cancel_requested'
            FROM holds h
            WHERE h.attempt=a.id AND h.state='held'
              AND OLD.account IN (h.consumer,h.provider)
              AND a.manifest->>'pool'=OLD.pool AND a.state IN ('leased','started')
            RETURNING a.id
        )
        INSERT INTO outbox(kind,entity,data)
        SELECT 'attempt.pool_withdrawn',id,jsonb_build_object('pool',OLD.pool,'account',OLD.account)
        FROM stopped;
    END IF;
    IF TG_OP IN ('INSERT','UPDATE') THEN
        INSERT INTO outbox(kind,entity,data)
        VALUES ('pool.member_added', NEW.account, jsonb_build_object('pool', NEW.pool));
    END IF;
    RETURN NULL;
END $$;

CREATE TRIGGER pool_membership_record AFTER INSERT OR UPDATE OR DELETE ON pool_members
FOR EACH ROW EXECUTE FUNCTION record_pool_membership();

-- Upgrade pools whose operator removed a member before this trigger existed.
WITH stopped AS (
    UPDATE attempts a SET state='cancel_requested'
    FROM holds h WHERE h.attempt=a.id AND h.state='held'
      AND a.state IN ('leased','started')
      AND (SELECT count(*) FROM pool_members p
           WHERE p.pool=a.manifest->>'pool' AND p.account IN (h.consumer,h.provider)) < 2
    RETURNING a.id,a.manifest->>'pool' AS pool
)
INSERT INTO outbox(kind,entity,data)
SELECT 'attempt.pool_withdrawn',id,jsonb_build_object('pool',pool,'source','migration') FROM stopped;
