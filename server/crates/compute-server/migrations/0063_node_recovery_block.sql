ALTER TABLE nodes
    DROP CONSTRAINT nodes_admission_block_check,
    ADD CONSTRAINT nodes_admission_block_check
        CHECK (admission_block IN ('low_disk', 'local_pause', 'local_stop', 'worker_limit', 'local_recovery'));
