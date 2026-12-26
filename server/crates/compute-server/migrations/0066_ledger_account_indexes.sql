-- Account-filtered ledger pages match both sides of each transfer.
CREATE INDEX transfers_by_debit ON transfers (debit, journal);
CREATE INDEX transfers_by_credit ON transfers (credit, journal);
