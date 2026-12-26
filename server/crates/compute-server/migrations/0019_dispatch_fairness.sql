-- Keep authorization reads compatible with heartbeats. A successful dispatch
-- advances the fairness clock in the same transaction as its lease and hold.
CREATE TABLE dispatch_fairness (
    tenant uuid PRIMARY KEY REFERENCES accounts,
    last_dispatch timestamptz NOT NULL
);
INSERT INTO dispatch_fairness(tenant,last_dispatch)
SELECT id,last_dispatch FROM accounts WHERE last_dispatch IS NOT NULL;
