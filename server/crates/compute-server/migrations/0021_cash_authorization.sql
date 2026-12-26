-- Serialize the appearance of payment risk with new cash-funded compute.
-- Unrelated webhook inserts and clearing existing risk do not need the gate.
CREATE TABLE cash_authorization_gate (
    singleton boolean PRIMARY KEY CHECK (singleton)
);
INSERT INTO cash_authorization_gate VALUES (true);
CREATE TRIGGER immutable_cash_gate BEFORE UPDATE OR DELETE ON cash_authorization_gate
    FOR EACH ROW EXECUTE FUNCTION immutable_rows();

CREATE FUNCTION blocks_cash(kind text, state text) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT state IN ('received','requires_reconciliation') AND kind IN
        ('charge.refunded','charge.dispute.created','charge.dispute.closed',
         'refund.updated','transfer.reversed','transfer.failed')
$$;
CREATE FUNCTION enter_cash_risk() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE gate boolean;
BEGIN
    IF TG_OP = 'UPDATE' THEN
        IF blocks_cash(OLD.kind, OLD.state) THEN RETURN NEW; END IF;
    END IF;
    SELECT singleton INTO STRICT gate FROM cash_authorization_gate WHERE singleton FOR UPDATE;
    RETURN NEW;
END
$$;
CREATE TRIGGER register_cash_risk BEFORE INSERT OR UPDATE OF kind,state ON payment_events
    FOR EACH ROW WHEN (blocks_cash(NEW.kind,NEW.state)) EXECUTE FUNCTION enter_cash_risk();
