-- Same eligibility for the table browser and the conditional DELETE.
-- This view exposes only non-bearer references. Check the caller separately.
CREATE VIEW revocable_customer_credentials AS
SELECT eligible.kind, eligible.account, eligible.management_id
FROM (
    SELECT 'tokens'::text AS kind, t.account, t.id AS management_id
    FROM active_client_tokens t
    UNION ALL
    SELECT 'console_sessions', s.account, s.management_id
    FROM console_sessions s
    WHERE s.scope = 'consumer' AND s.expires > statement_timestamp()
      AND (s.password_account = s.account OR EXISTS (
          SELECT 1 FROM tokens t
          JOIN active_client_tokens active ON active.account=t.account AND active.id=t.management_id
          WHERE t.digest=s.credential AND t.account=s.account AND t.scope=s.scope
      ))
) eligible
JOIN accounts a ON a.id=eligible.account
WHERE NOT a.disabled AND a.id <> '00000000-0000-0000-0000-000000000001'
  AND eligible.management_id IS NOT NULL
  AND NOT EXISTS (
      SELECT 1 FROM console_passwords p WHERE p.account=a.id AND p.scope='admin'
  );

DROP INDEX database_table_history;
CREATE INDEX database_table_history ON outbox ((data->>'table'),id DESC)
    WHERE kind IN ('console.database_row_added','console.database_row_deleted',
                   'console.database_row_revoked','console.database_change_rejected','console.database_table_viewed');
