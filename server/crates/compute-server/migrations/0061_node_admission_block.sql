ALTER TABLE nodes ADD COLUMN admission_block text
    CHECK (admission_block IN ('low_disk', 'local_pause', 'local_stop', 'worker_limit'));
