-- Global claim and tenant pagination order schedules by the same tie-breaker.
CREATE INDEX schedules_due_at ON schedules (next_at, id)
    WHERE NOT paused AND next_at IS NOT NULL;

DROP INDEX schedule_owner;
CREATE INDEX schedule_owner ON schedules (tenant, next_at, id) WHERE NOT paused;

-- Pickup expiry locks a bounded page in deadline and attempt order.
DROP INDEX waiting_delivery;
CREATE INDEX waiting_delivery ON attempts (result_until, id) WHERE state = 'awaiting_delivery';
