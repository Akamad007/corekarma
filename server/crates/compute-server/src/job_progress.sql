SELECT detail FROM consumer_job_live_details WHERE tenant = $1 AND job = ANY($2::uuid[]);
