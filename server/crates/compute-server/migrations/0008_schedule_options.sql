ALTER TABLE schedules ADD COLUMN options jsonb NOT NULL DEFAULT '{"max_active_runs":1,"catch_up_count":0,"catch_up_age_s":0}';
ALTER TABLE occurrences ADD COLUMN snapshot jsonb;
CREATE INDEX schedule_owner ON schedules(tenant,next_at) WHERE NOT paused;
