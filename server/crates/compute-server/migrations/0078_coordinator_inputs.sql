ALTER TABLE artifacts
    ADD COLUMN input_data bytea,
    ADD CONSTRAINT artifact_input_data_size
        CHECK (input_data IS NULL OR (octet_length(input_data) = bytes AND bytes BETWEEN 0 AND 8388608));

CREATE INDEX artifacts_coordinator_inputs_by_tenant
    ON artifacts (tenant) INCLUDE (bytes)
    WHERE input_data IS NOT NULL;
