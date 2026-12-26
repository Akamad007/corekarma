GRANT USAGE ON SEQUENCE outbox_id_seq TO pool_runtime;
GRANT SELECT ON _sqlx_migrations, cash_authorization_gate,
    active_client_tokens, consumer_job_live_details, consumer_job_names, consumer_job_triage,
    node_capacity_review, revocable_customer_credentials, task_live_progress TO pool_runtime;

-- Explicit lists prevent an upgrade from silently granting access to future
-- tables. The history, ledger and award records only need SELECT and INSERT.
GRANT SELECT, INSERT ON
    accounts, admission_limits, artifacts, attempt_evidence, attempts, catalog, connected_accounts,
    console_invitations, console_passwords, console_sessions, consumer_batch_requests, consumer_batches,
    consumer_peer_health, cpu_tariff_carry, dispatch_fairness, enrollment_receipts, gpu_memory_failures,
    holds, job_copy_sources, jobs, journals, node_capacity_approvals, node_capacity_challenges,
    node_capacity_gpus, node_capacity_reports, node_previous_certs, node_rotation, nodes, occurrences,
    oidc_identities, onboarding_intents, outbox, payment_events, payment_operations, pool_members,
    purchases, registration_credits, admin_credit_grants, schedules, submissions, tasks, tokens, transfer_admissions,
    transfer_grants, transfer_receipts, transfer_source_reports, transfers, validation_rejections,
    wallets, web_submission_recovery TO pool_runtime;
GRANT UPDATE ON
    accounts, admission_limits, artifacts, attempts, catalog, connected_accounts, console_invitations,
    console_passwords, consumer_peer_health, cpu_tariff_carry, dispatch_fairness, holds, jobs,
    node_capacity_approvals, node_capacity_challenges, node_capacity_reports, node_rotation, nodes,
    onboarding_intents, payment_events, payment_operations, purchases, schedules, tasks, tokens,
    wallets TO pool_runtime;
GRANT DELETE ON
    admission_limits, console_sessions, node_capacity_approvals, node_capacity_challenges,
    node_capacity_gpus, node_previous_certs, oidc_identities, pool_members, tokens,
    web_submission_recovery TO pool_runtime;

-- PostgreSQL requires UPDATE on a column even for SELECT ... FOR SHARE.
GRANT UPDATE (singleton) ON cash_authorization_gate TO pool_runtime;
GRANT UPDATE (issued_at) ON console_sessions TO pool_runtime;
GRANT UPDATE (expires) ON node_previous_certs TO pool_runtime;
GRANT UPDATE (issuer) ON oidc_identities TO pool_runtime;
GRANT UPDATE (pool) ON pool_members TO pool_runtime;
GRANT UPDATE (id) ON transfer_grants TO pool_runtime;

GRANT SELECT, INSERT, DELETE ON result_rendezvous TO pool_runtime;
-- The expiry sweep locks rows with FOR UPDATE SKIP LOCKED.
GRANT UPDATE (transfer) ON result_rendezvous TO pool_runtime;
