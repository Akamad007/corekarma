WITH entries AS MATERIALIZED (
  SELECT j.id, j.business_key, j.asset, t.debit, t.credit, t.amount::numeric
  FROM journals j LEFT JOIN transfers t ON t.journal = j.id
  WHERE j.asset IN ('purchased-usd', 'provider-payable-usd')
), movements AS (
  SELECT debit AS account, asset, -amount AS amount FROM entries WHERE debit IS NOT NULL
  UNION ALL
  SELECT credit, asset, amount FROM entries WHERE credit IS NOT NULL
), balances AS (
  SELECT account, asset, sum(amount) AS amount FROM movements GROUP BY account, asset
), operation_terms AS (
  SELECT id, kind, account, state, cents::numeric * $2::bigint AS amount,
         CASE kind WHEN 'refund' THEN 'purchased-usd' ELSE 'provider-payable-usd' END AS asset
  FROM payment_operations WHERE kind IN ('refund', 'transfer')
), reservations AS (
  SELECT consumer AS account, asset, maximum::numeric AS amount
  FROM holds WHERE asset = 'purchased-usd' AND state = 'held'
  UNION ALL
  SELECT account, asset, amount FROM operation_terms
  WHERE state IN ('requested', 'submitted', 'requires_reconciliation')
), reserved AS (
  SELECT account, asset, sum(amount) AS amount FROM reservations GROUP BY account, asset
), cash_wallets AS MATERIALIZED (
  SELECT account, asset, balance, held FROM wallets
  WHERE asset IN ('purchased-usd', 'provider-payable-usd')
), settled_jobs AS (
  SELECT h.attempt, h.consumer, h.provider, h.charged::numeric AS amount,
         (CASE a.state WHEN 'terminated' THEN 'gpu-memory-exhausted' ELSE 'accepted' END)
         || '/' || h.attempt AS key_prefix
  FROM holds h JOIN attempts a ON a.id = h.attempt
  WHERE h.asset = 'purchased-usd' AND h.state = 'settled' AND h.charged > 0
), expected(id, business_key, asset, debit, credit, amount) AS (
  SELECT id, 'purchase/' || id, 'purchased-usd', $1::uuid, customer, cents::numeric * $2::bigint
  FROM purchases WHERE state = 'credited'
  UNION ALL
  SELECT id, 'stripe/' || kind || '/' || id, asset, account, $1::uuid, amount
  FROM operation_terms WHERE state = 'settled'
  UNION ALL
  SELECT attempt, key_prefix || '/capture', 'purchased-usd', consumer, $1::uuid, amount
  FROM settled_jobs
  UNION ALL
  SELECT attempt, key_prefix || '/payable', 'provider-payable-usd', $1::uuid, provider, amount
  FROM settled_jobs
), findings AS (
  SELECT 'wallet_balance/' || COALESCE(w.asset, b.asset) AS reason,
         COALESCE(w.account, b.account) AS record
  FROM cash_wallets w FULL JOIN balances b USING (account, asset)
  WHERE w.balance IS DISTINCT FROM COALESCE(b.amount, 0)
  UNION ALL
  SELECT 'wallet_holds/' || COALESCE(w.asset, r.asset), COALESCE(w.account, r.account)
  FROM cash_wallets w FULL JOIN reserved r USING (account, asset)
  WHERE w.held IS DISTINCT FROM COALESCE(r.amount, 0)
  UNION ALL
  SELECT CASE WHEN a.id IS NULL THEN 'missing_payment_movement'
              WHEN e.id IS NULL THEN 'unexpected_payment_movement'
              ELSE 'payment_movement_mismatch' END,
         COALESCE(e.id, a.id)
  FROM expected e FULL JOIN entries a USING (business_key)
  WHERE (e.asset, e.debit, e.credit, e.amount) IS DISTINCT FROM (a.asset, a.debit, a.credit, a.amount)
)
SELECT reason, record, count(*) OVER () FROM findings ORDER BY reason, record LIMIT 25
