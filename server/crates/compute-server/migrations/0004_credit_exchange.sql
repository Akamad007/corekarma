-- The private operator supplies finite seed credits through an audited genesis
-- transfer from its issuance account. Jobs only transfer existing balances.
INSERT INTO accounts(id,name,disabled) VALUES('00000000-0000-0000-0000-000000000001','pool-issuance',true);
CREATE TABLE wallets (
 account uuid NOT NULL REFERENCES accounts, asset text NOT NULL CHECK(asset IN ('contribution','promotional','purchased-usd','provider-payable-usd')),
 balance bigint NOT NULL DEFAULT 0, held bigint NOT NULL DEFAULT 0 CHECK(held>=0),
 daily_cap bigint NOT NULL DEFAULT 1000000000 CHECK(daily_cap>=0),
 monthly_cap bigint NOT NULL DEFAULT 5000000000 CHECK(monthly_cap>=0),
 PRIMARY KEY(account,asset), CHECK(balance>=held OR account='00000000-0000-0000-0000-000000000001')
);
CREATE TABLE pool_members(account uuid REFERENCES accounts,pool text NOT NULL,PRIMARY KEY(account,pool));
CREATE TABLE holds (
 attempt uuid PRIMARY KEY REFERENCES attempts, job uuid NOT NULL REFERENCES jobs, consumer uuid NOT NULL REFERENCES accounts,provider uuid NOT NULL REFERENCES accounts,
 asset text NOT NULL,maximum bigint NOT NULL CHECK(maximum>=0), charged bigint NOT NULL DEFAULT 0 CHECK(charged>=0 AND charged<=maximum),
 state text NOT NULL DEFAULT 'held' CHECK(state IN ('held','settled','released')),created timestamptz NOT NULL DEFAULT now(),CHECK(consumer<>provider)
);
CREATE INDEX period_spend ON holds(consumer,asset,created);
CREATE FUNCTION release_failed_hold() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE reservation holds%ROWTYPE;
BEGIN
 IF NEW.state IN ('recovering','termination_unconfirmed','terminated') THEN
  UPDATE holds SET state='released' WHERE attempt=NEW.id AND state='held' RETURNING * INTO reservation;
  IF FOUND THEN UPDATE wallets SET held=held-reservation.maximum WHERE account=reservation.consumer AND asset=reservation.asset; END IF;
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER release_failed AFTER UPDATE OF state ON attempts FOR EACH ROW EXECUTE FUNCTION release_failed_hold();
