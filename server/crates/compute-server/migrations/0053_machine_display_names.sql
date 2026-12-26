ALTER TABLE nodes ADD COLUMN label text CHECK (
    label IS NULL OR (char_length(label) BETWEEN 1 AND 64 AND btrim(label) <> '')
);
