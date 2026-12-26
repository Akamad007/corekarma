-- The ledger counterparty is never an interactive principal. Use the normal
-- suspension triggers for an installation that previously enabled it.
UPDATE accounts SET disabled=true
 WHERE id='00000000-0000-0000-0000-000000000001' AND NOT disabled;
ALTER TABLE accounts ADD CONSTRAINT issuance_account_disabled
    CHECK (id <> '00000000-0000-0000-0000-000000000001' OR disabled);

-- Checking for another administrator should not scan customer credentials.
CREATE INDEX console_administrators ON console_passwords(account) WHERE scope='admin';
