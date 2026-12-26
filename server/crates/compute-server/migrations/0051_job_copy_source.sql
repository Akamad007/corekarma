CREATE TABLE job_copy_sources (
    job uuid PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
    source_job uuid NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    source_shards integer[],
    CHECK (job <> source_job),
    -- NULL denotes a full copy, where source and destination shard numbers match.
    CHECK (source_shards IS NULL OR cardinality(source_shards) > 0)
);

CREATE INDEX job_copy_sources_source_job ON job_copy_sources (source_job);
