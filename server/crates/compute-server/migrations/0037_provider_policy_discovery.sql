-- Latest policy from an authenticated claim poll. Never returned to consumers.
ALTER TABLE nodes ADD COLUMN reported_policy jsonb;
