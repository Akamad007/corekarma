WITH entries AS MATERIALIZED (
    SELECT j.id, j.business_key, t.debit, t.credit, t.amount
    FROM journals j LEFT JOIN transfers t ON t.journal = j.id
    WHERE j.asset = 'contribution'
), contributions AS (
    SELECT debit AS account, -amount::numeric AS amount FROM entries WHERE debit IS NOT NULL
    UNION ALL
    SELECT credit, amount::numeric FROM entries WHERE credit IS NOT NULL
), expected_balance AS (
    SELECT account, SUM(amount) AS amount FROM contributions GROUP BY account
), expected_held AS (
    SELECT consumer AS account, SUM(maximum) AS amount
    FROM holds WHERE asset = 'contribution' AND state = 'held' GROUP BY consumer
), credit_wallets AS MATERIALIZED (
    SELECT account, balance, held FROM wallets WHERE asset = 'contribution'
), cpu_receipts AS (
    -- Include zero-charge work. It can change what the next job owes.
    SELECT a.id AS attempt, h.consumer, h.provider, h.charged,
           a.manifest #>> '{quote,meter}' AS meter,
           a.receipt -> 'cpu_us' AS cpu_us,
           (a.receipt ->> 'cpu_us')::numeric *
               (a.manifest #>> '{quote,cpu_rate}')::numeric AS raw_cpu,
           a.manifest AS manifest, a.receipt AS receipt,
           t.shard, jsonb_array_length(j.definition->'tasks') AS task_count,
           j.definition->'quote' AS original_quote,
           (a.state = 'accepted' AND h.state = 'settled' AND h.asset = 'contribution'
            AND a.manifest #>> '{quote,asset}' = h.asset
            AND a.manifest ->> 'tenant' = h.consumer::text
            AND a.manifest ->> 'job' = h.job::text
            AND a.manifest ->> 'attempt' = a.id::text
            AND a.receipt ->> 'attempt' = a.id::text
            AND n.owner_id = h.provider) AS scope_matches,
           CASE WHEN e.evidence ->> 'purpose' = 'cpu-settlement-v2'
                THEN (e.evidence ->> 'payload')::jsonb END AS proof
    FROM attempts a
    JOIN nodes n ON n.id = a.node
    JOIN tasks t ON t.id = a.task JOIN jobs j ON j.id = t.job
    LEFT JOIN holds h ON h.attempt = a.id
    LEFT JOIN attempt_evidence e ON e.attempt = a.id AND e.kind = 'cpu-settlement'
    WHERE (a.state = 'accepted' AND a.manifest #>> '{quote,asset}' = 'contribution')
       OR (h.state = 'settled' AND h.asset = 'contribution'
           AND a.manifest #>> '{quote,meter}' IN ('cpu-v1','cpu-v2','cpu-v3','gpu-result-v1'))
), task_prices AS (
    SELECT *,
           CASE WHEN meter IN ('cpu-v3','gpu-result-v1') THEN
               1000000 / NULLIF(task_count,0) + (shard < 1000000 % NULLIF(task_count,0))::int
           ELSE 0 END AS minimum
    FROM cpu_receipts
), cpu_charges AS MATERIALIZED (
    SELECT *, GREATEST(raw_cpu, minimum::numeric * 1000000) AS measured,
           (proof ->> 'carry_in')::numeric AS incoming,
              (proof ->> 'carry_out')::numeric AS outgoing
    FROM task_prices
), expected_carry AS (
    -- Settlement order can differ from submission order. Summing unrounded
    -- value minus paid whole units cancels all intermediate fractions.
    SELECT consumer, provider, SUM(measured - charged::numeric * 1000000) AS remainder
    FROM cpu_charges WHERE meter IN ('cpu-v2','cpu-v3') AND scope_matches
    GROUP BY consumer, provider
), recorded_carry AS (
    SELECT consumer, provider, remainder FROM cpu_tariff_carry WHERE asset = 'contribution'
), findings AS (
    SELECT 'wallet_balance' AS reason, COALESCE(w.account,b.account) AS record
    FROM credit_wallets w FULL JOIN expected_balance b USING (account)
    WHERE w.balance IS DISTINCT FROM COALESCE(b.amount,0)
    UNION ALL
    SELECT 'wallet_holds', COALESCE(w.account,h.account)
    FROM credit_wallets w FULL JOIN expected_held h USING (account)
    WHERE w.held IS DISTINCT FROM COALESCE(h.amount,0)
    UNION ALL
    SELECT CASE WHEN meter='gpu-result-v1' THEN 'gpu_result_charge' ELSE 'cpu_charge' END, attempt FROM cpu_charges
    WHERE (scope_matches AND raw_cpu >= 0
      AND (meter NOT IN ('cpu-v3','gpu-result-v1') OR (
        manifest->'quote' = original_quote AND shard >= 0 AND shard < task_count
        AND manifest->'credit_share' = jsonb_build_object('index',shard,'count',task_count)
        AND (original_quote->>'budget')::numeric >= 1000000))
      AND CASE meter
               WHEN 'cpu-v1' THEN charged = div(measured, 1000000)
               WHEN 'gpu-result-v1' THEN charged = minimum
            AND original_quote->>'cpu_rate' = '0' AND original_quote->>'gpu_rate' = '0'
            AND manifest#>>'{resources,gpus}' = '1'
            AND receipt#>>'{gpu,uuid}' = manifest#>>'{gpu_uuids,0}'
        ELSE meter IN ('cpu-v2','cpu-v3') AND
                   proof ->> 'provider' = provider::text
                   AND proof -> 'cpu_us' = cpu_us
                   AND proof -> 'charge' = to_jsonb(charged)
                   AND incoming BETWEEN 0 AND 999999
                   AND outgoing BETWEEN 0 AND 999999
                   AND measured + incoming = charged::numeric * 1000000 + outgoing
           END) IS NOT TRUE
    UNION ALL
    SELECT 'cpu_carry', COALESCE(e.consumer,r.consumer)
    FROM expected_carry e FULL JOIN recorded_carry r USING (consumer,provider)
    WHERE e.remainder IS DISTINCT FROM r.remainder
    UNION ALL
    SELECT 'journal_transfer', e.id FROM entries e
    WHERE e.amount IS NULL OR NOT (
        (e.business_key ~ '^private-grant/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
         AND e.debit = $1 AND e.amount <= $2
           AND EXISTS (SELECT FROM registration_credits r WHERE r.account=e.credit AND r.node IS NULL))
       OR (e.business_key='registration/' || e.credit::text AND e.debit=$1 AND e.amount=$3
           AND EXISTS (SELECT FROM registration_credits r WHERE r.account=e.credit AND r.node IS NOT NULL))
    OR (e.debit=$1 AND EXISTS (
        SELECT FROM admin_credit_grants g
        WHERE e.business_key=g.business_key
          AND g.account=e.credit AND g.amount=e.amount
    ))
        OR EXISTS (
            SELECT 1 FROM holds h
            WHERE h.attempt = CASE WHEN split_part(e.business_key,'/',2) ~
                '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
                THEN split_part(e.business_key,'/',2)::uuid END
              AND e.business_key IN ('accepted/' || h.attempt, 'gpu-memory-exhausted/' || h.attempt)
              AND h.asset = 'contribution' AND h.state = 'settled'
              AND (h.consumer,h.provider,h.charged) = (e.debit,e.credit,e.amount)
        )
    )
    UNION ALL
    SELECT 'registration_credit', r.account
    FROM registration_credits r
    WHERE NOT EXISTS (
        SELECT FROM entries e WHERE e.credit=r.account AND e.debit=$1
          AND CASE WHEN r.node IS NULL THEN e.business_key LIKE 'private-grant/%'
                   ELSE e.business_key='registration/' || r.account::text AND e.amount=$3 END
    )
    UNION ALL
 SELECT 'admin_credit_grant', g.id
 FROM admin_credit_grants g
 WHERE NOT EXISTS (
    SELECT FROM entries e
    WHERE e.business_key=g.business_key
      AND (e.debit,e.credit,e.amount)=($1,g.account,g.amount)
 )
 UNION ALL
 SELECT 'settled_hold', h.attempt FROM holds h
    WHERE h.asset = 'contribution' AND h.state = 'settled' AND h.charged > 0
      AND 1 <> (
          SELECT count(*) FROM journals j JOIN transfers t ON t.journal = j.id
          WHERE j.asset = 'contribution'
            AND j.business_key IN ('accepted/' || h.attempt, 'gpu-memory-exhausted/' || h.attempt)
            AND (t.debit,t.credit,t.amount) = (h.consumer,h.provider,h.charged)
      )
)
SELECT reason, record, count(*) OVER () FROM findings ORDER BY reason, record LIMIT 25
