-- Never infer eligibility from today's wallet balance. Spending all credits,
-- revoking a machine and re-enrolling must not reset a lifetime award.
CREATE TABLE registration_credits (
    account uuid PRIMARY KEY REFERENCES accounts(id),
    node uuid UNIQUE REFERENCES nodes(id),
    host_fingerprint text UNIQUE,
    report_id uuid,
    approved_by uuid REFERENCES accounts(id),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK (num_nonnulls(node,host_fingerprint,report_id,approved_by) IN (0,4))
);

-- Preserve existing operator-funded accounts without retroactive adjustments.
-- A null node means prior funding, never a new registration award.
INSERT INTO registration_credits(account,recorded_at)
SELECT t.credit,min(j.created) FROM transfers t JOIN journals j ON j.id=t.journal
WHERE j.asset='contribution' AND t.debit='00000000-0000-0000-0000-000000000001'
GROUP BY t.credit;

CREATE TRIGGER immutable_registration_credits BEFORE UPDATE OR DELETE ON registration_credits
FOR EACH ROW EXECUTE FUNCTION immutable_rows();

-- Reject even an old CLI issuing arbitrary credits against the upgraded DB.
CREATE FUNCTION check_credit_issuance() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE entry journals%ROWTYPE;
BEGIN
    SELECT * INTO STRICT entry FROM journals WHERE id=NEW.journal;
    IF entry.asset='contribution' AND (
        NEW.amount<>10000000 OR entry.business_key<>'registration/' || NEW.credit::text
        OR NOT EXISTS (SELECT FROM registration_credits
                       WHERE account=NEW.credit AND node IS NOT NULL)
    ) THEN
        RAISE EXCEPTION 'contribution issuance requires a unique registration award';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER credit_issuance BEFORE INSERT ON transfers
FOR EACH ROW WHEN (NEW.debit='00000000-0000-0000-0000-000000000001')
EXECUTE FUNCTION check_credit_issuance();
