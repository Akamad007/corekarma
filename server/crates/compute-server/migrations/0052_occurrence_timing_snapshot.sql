-- Historical occurrences retain NULL if the original rule was never recorded.
ALTER TABLE occurrences
  ADD COLUMN timing_snapshot jsonb,
  ADD COLUMN utc_offset_seconds integer CHECK (utc_offset_seconds BETWEEN -86399 AND 86399);
