ALTER TABLE transfer_grants ADD COLUMN result_request_sha text
 CHECK(result_request_sha IS NULL OR (kind='encrypted_result' AND result_request_sha ~ '^[0-9a-f]{64}$'));

CREATE UNIQUE INDEX transfer_grants_result_request ON transfer_grants(result_request_sha)
 WHERE result_request_sha IS NOT NULL;
