-- A fresh Connect notification invalidates cached transfer eligibility until
-- the coordinator retrieves the current account. An exact webhook retry takes
-- ON CONFLICT DO NOTHING, so the AFTER INSERT trigger does not run again.
CREATE INDEX pending_connect_updates ON payment_events(object_id)
    WHERE kind='account.updated' AND state IN ('received','requires_reconciliation');

CREATE FUNCTION suspend_connect_until_refresh() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE connected_accounts SET transfers_enabled=false WHERE stripe_id=NEW.object_id;
    RETURN NEW;
END
$$;
CREATE TRIGGER connect_refresh_needed AFTER INSERT ON payment_events
    FOR EACH ROW WHEN (NEW.kind='account.updated')
    EXECUTE FUNCTION suspend_connect_until_refresh();

-- Old workers could have applied account snapshots out of order. Queue a
-- current-state lookup from a real, previously processed notification for
-- each mapped account that has no outstanding review. Record each replay.
WITH latest AS (
    SELECT DISTINCT ON (c.owner_id) c.owner_id,e.id
    FROM connected_accounts c JOIN payment_events e ON e.object_id=c.stripe_id
    WHERE e.kind='account.updated' AND e.state='processed'
      AND NOT EXISTS (
          SELECT FROM payment_events pending WHERE pending.object_id=c.stripe_id
            AND pending.kind='account.updated' AND pending.state IN ('received','requires_reconciliation')
      )
    ORDER BY c.owner_id,e.received DESC,e.id DESC
), replay AS (
    UPDATE payment_events e SET state='received',next_check=clock_timestamp(),tries=0,review_reason=NULL
    FROM latest WHERE e.id=latest.id RETURNING latest.owner_id,e.id
)
INSERT INTO outbox(kind,entity,data)
    SELECT 'connect.refresh_requested',owner_id,jsonb_build_object('event',id,'migration',23) FROM replay;

UPDATE connected_accounts SET transfers_enabled=false WHERE transfers_enabled;
