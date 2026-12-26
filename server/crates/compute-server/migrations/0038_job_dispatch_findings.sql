ALTER TABLE jobs
    ADD COLUMN pending_reason_code text,
    ADD COLUMN pending_reason_since timestamptz,
    ADD COLUMN pending_reason_detail text;
