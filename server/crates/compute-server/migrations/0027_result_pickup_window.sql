ALTER TABLE attempts ADD COLUMN result_available_at timestamptz;
UPDATE attempts SET result_available_at=result_until-interval '24 hours' WHERE result_until IS NOT NULL;
CREATE INDEX attempts_by_provider_result ON attempts(node, (receipt->>'output_sha256'))
    WHERE result_until IS NOT NULL;

CREATE OR REPLACE FUNCTION release_failed_hold() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE reservation holds%ROWTYPE;
BEGIN
 IF NEW.state IN ('recovering','termination_unconfirmed','terminated','completed_uncollected') THEN
   UPDATE holds SET state='released' WHERE attempt=NEW.id AND state='held' RETURNING * INTO reservation;
   IF FOUND THEN
     UPDATE wallets SET held=held-reservation.maximum WHERE account=reservation.consumer AND asset=reservation.asset;
   END IF;
 END IF;
 RETURN NEW;
END $$;
