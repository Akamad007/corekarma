CREATE TABLE admin_credit_grants (
    id uuid PRIMARY KEY,
    business_key text GENERATED ALWAYS AS ('admin-credit/' || id::text) STORED UNIQUE,
    account uuid NOT NULL REFERENCES accounts,
    operator uuid NOT NULL REFERENCES accounts,
    amount bigint NOT NULL CHECK (amount BETWEEN 1000000 AND 1000000000 AND amount % 1000000 = 0),
    reason text NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 200 AND reason !~ '[[:cntrl:]]'),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK (operator <> account)
);
CREATE INDEX admin_credit_grants_account ON admin_credit_grants(account, recorded_at DESC);
CREATE INDEX admin_credit_grants_operator ON admin_credit_grants(operator);
CREATE TRIGGER immutable_admin_credit_grants BEFORE UPDATE OR DELETE ON admin_credit_grants
FOR EACH ROW EXECUTE FUNCTION immutable_rows();

CREATE OR REPLACE FUNCTION check_credit_issuance() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    entry journals%ROWTYPE;
BEGIN
    SELECT * INTO STRICT entry FROM journals WHERE id = NEW.journal;
    IF entry.asset = 'contribution'
       AND NOT (
           (NEW.amount = 10000000
            AND entry.business_key = 'registration/' || NEW.credit::text
            AND EXISTS (SELECT FROM registration_credits WHERE account = NEW.credit AND node IS NOT NULL))
           OR EXISTS (
               SELECT FROM admin_credit_grants g
               WHERE entry.business_key = g.business_key
                 AND g.account = NEW.credit AND g.amount = NEW.amount
           )
       )
    THEN
        RAISE EXCEPTION 'contribution issuance requires a qualified registration or audited administrator grant';
    END IF;
    RETURN NEW;
END $$;
