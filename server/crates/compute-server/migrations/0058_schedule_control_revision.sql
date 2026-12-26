ALTER TABLE schedules ADD COLUMN control_revision bigint NOT NULL DEFAULT 1 CHECK (control_revision > 0);
