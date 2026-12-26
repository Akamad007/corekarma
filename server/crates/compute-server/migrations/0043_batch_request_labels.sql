-- The API validates the 64-character limit. Limit stored bytes independently
-- so a database using SQL_ASCII still accepts labels validated as UTF-8.
ALTER TABLE consumer_batch_requests ADD COLUMN label text
    CHECK (label IS NULL OR octet_length(label) BETWEEN 1 AND 256);
