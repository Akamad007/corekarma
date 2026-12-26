-- Limit scrape work to live attempts, exceptional events and review queues.
-- ready_tasks, holds_active_consumer and schedules_due_at already cover the rest.
CREATE INDEX metrics_live_attempts ON attempts(state)
    WHERE state IN ('leased','started','cancel_requested','termination_unconfirmed',
                    'recovering','awaiting_delivery');
CREATE INDEX metrics_dispatch_events ON outbox(kind)
    WHERE kind IN ('attempt.fenced','policy.denied');
CREATE INDEX metrics_failed_tasks ON tasks(state) WHERE state='failed';
CREATE INDEX metrics_event_review ON payment_events(state) WHERE state='requires_reconciliation';
CREATE INDEX metrics_operation_review ON payment_operations(state) WHERE state='requires_reconciliation';
