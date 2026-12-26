CREATE FUNCTION compute_spending_periods(
    customer uuid,
    payment_asset text,
    observed_at timestamptz,
    target_job uuid DEFAULT NULL
) RETURNS TABLE (
    job_spend numeric,
    daily_spend numeric,
    monthly_spend numeric,
    daily_reset timestamptz,
    monthly_reset timestamptz
) LANGUAGE sql STABLE AS $$
    WITH bounds AS (
        SELECT date_trunc('day', observed_at, 'UTC') AS day_start,
               date_trunc('month', observed_at, 'UTC') AS month_start
    )
    SELECT spend.*,
           ((day_start AT TIME ZONE 'UTC') + interval '1 day') AT TIME ZONE 'UTC',
           ((month_start AT TIME ZONE 'UTC') + interval '1 month') AT TIME ZONE 'UTC'
    FROM bounds
    CROSS JOIN LATERAL (
        SELECT COALESCE(sum(amount) FILTER (WHERE job = target_job), 0),
               COALESCE(sum(amount) FILTER (WHERE created >= day_start), 0),
               COALESCE(sum(amount) FILTER (WHERE created >= month_start), 0)
        FROM (
            SELECT job, created, CASE WHEN state = 'held' THEN maximum ELSE charged END AS amount
            FROM holds
            WHERE consumer = customer AND asset = payment_asset AND state IN ('held', 'settled')
              AND (job = target_job OR created >= month_start)
        ) entries
    ) spend;
$$;
