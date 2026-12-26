-- Lock one task before expanding a potentially large array. The empty JSON
-- path reads the complete document once. Materialization keeps PostgreSQL
-- from fetching and decompressing it again for every JSON operation.
WITH picked AS MATERIALIZED (
    SELECT t.id, t.fence, t.shard, t.retry_until, j.definition,
           CASE WHEN t.gpu_retry IS NULL THEN ($3::text[])[1] ELSE retry.device END AS device
    FROM tasks t JOIN jobs j ON j.id = t.job
    -- An incompatible retry must not block an unrelated shard. The two
    -- arrays contain available UUIDs and their approved nominal GiB in poll order.
    LEFT JOIN LATERAL (
        SELECT candidate.device
        FROM gpu_memory_failures f
        CROSS JOIN unnest($3::text[], $4::integer[]) WITH ORDINALITY candidate(device, gib, pos)
        WHERE f.attempt = (t.gpu_retry->>'attempt')::uuid AND candidate.device <> f.gpu_uuid
          AND CASE t.gpu_retry->>'class'
                WHEN 'same_vram' THEN candidate.gib = f.vram_gib
                WHEN 'larger_vram' THEN candidate.gib > f.vram_gib
                ELSE false END
        ORDER BY candidate.pos LIMIT 1
    ) retry ON t.gpu_retry IS NOT NULL
    WHERE t.job = $1 AND (t.gpu_retry IS NULL OR retry.device IS NOT NULL) AND t.state = 'queued' AND t.avoid_node IS DISTINCT FROM $2
      AND COALESCE(t.retry_until, j.deadline) > now()
    ORDER BY t.shard
    LIMIT 1 FOR UPDATE OF t SKIP LOCKED
), payload AS MATERIALIZED (
    SELECT id, fence, shard, retry_until, device, definition #> '{}' AS body
    FROM picked
)
SELECT id, fence, shard, retry_until, device, jsonb_array_length(body->'tasks') AS task_count,
       jsonb_set(body, '{tasks}', jsonb_build_array(body #> ARRAY['tasks', shard::text])) AS definition
FROM payload
WHERE jsonb_typeof(body->'tasks') = 'array';
