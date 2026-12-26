ALTER TABLE nodes
    DROP CONSTRAINT nodes_admission_block_check,
    ADD COLUMN admission_block_at timestamptz,
    ADD CONSTRAINT nodes_admission_block_check CHECK (admission_block IN
        ('low_disk', 'local_pause', 'local_stop', 'worker_limit', 'local_recovery', 'runtime_unavailable'));

UPDATE nodes SET admission_block_at = capacity_reported_at WHERE admission_block IS NOT NULL;
