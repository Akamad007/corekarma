ALTER TABLE jobs ADD COLUMN label text
    CHECK (label IS NULL OR octet_length(label) BETWEEN 1 AND 256);

CREATE INDEX submissions_job_reference ON submissions (tenant, (response->>'job'))
    WHERE response ? 'job';
CREATE INDEX submissions_schedule_reference ON submissions (tenant, (response->>'schedule'))
    WHERE response ? 'schedule';
CREATE INDEX batch_requests_named_reference ON consumer_batch_requests (tenant, request_id)
    WHERE label IS NOT NULL;

CREATE VIEW consumer_job_names AS
SELECT j.id AS job, j.tenant, j.label AS custom_label,
       COALESCE(j.label, (
           SELECT r.label
             FROM submissions s
             JOIN consumer_batch_requests r
               ON r.tenant = s.tenant AND r.request_id = s.request_id
              AND r.request_hash = s.request_hash AND r.label IS NOT NULL
             JOIN consumer_batches b ON b.tenant = r.tenant AND b.id = r.batch_id
            WHERE s.tenant = j.tenant AND (
                  (o.schedule_id IS NULL AND s.response ? 'job' AND s.response->>'job' = j.id::text)
                  OR (o.schedule_id IS NOT NULL AND s.response ? 'schedule' AND s.response->>'schedule' = o.schedule_id::text)
            )
            ORDER BY b.created_at, b.id LIMIT 1
       )) AS label
  FROM jobs j JOIN occurrences o ON o.id = j.occurrence;
