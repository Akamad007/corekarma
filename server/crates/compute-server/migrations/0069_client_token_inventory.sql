-- Keep bearer material out of listings and audit records. Set defaults
-- separately so the volatile UUID default does not rewrite expired history.
ALTER TABLE tokens ADD COLUMN management_id uuid, ADD COLUMN issued_at timestamptz;
ALTER TABLE tokens ALTER COLUMN management_id SET DEFAULT gen_random_uuid(),
                   ALTER COLUMN issued_at SET DEFAULT clock_timestamp();

-- Legacy issue times are unknown. Give live customer credentials an ID
-- without changing their expiry or their original authentication source.
UPDATE tokens SET management_id = gen_random_uuid()
WHERE scope IN ('consumer','consumer_read') AND NOT consumed AND expires > statement_timestamp();
CREATE UNIQUE INDEX tokens_management_id ON tokens(management_id)
    WHERE management_id IS NOT NULL AND scope IN ('consumer','consumer_read');

-- Only metadata. Both quota enforcement and self-service use this definition.
CREATE VIEW active_client_tokens AS
SELECT t.account, t.management_id AS id, t.scope, t.issued_at, t.expires,
       CASE WHEN t.password_generation IS NOT NULL THEN 'password'
            WHEN t.oidc_issuer IS NOT NULL THEN 'oidc'
            ELSE 'operator' END AS source
FROM tokens t JOIN accounts a ON a.id=t.account
WHERE t.scope IN ('consumer','consumer_read') AND NOT t.consumed
  AND t.expires>statement_timestamp() AND NOT a.disabled
  AND (t.password_generation IS NULL OR t.password_generation=a.password_generation);
