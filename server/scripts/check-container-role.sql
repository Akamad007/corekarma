-- Disposable pool only. Exercise permissions with the actual runtime login.
BEGIN;
SET LOCAL statement_timeout = '5s';
DO $test$
DECLARE
    operation text;
BEGIN
    IF current_user <> 'pool_runtime' OR current_user <> session_user THEN
        RAISE EXCEPTION 'Expected a real pool_runtime session';
    END IF;
    FOREACH operation IN ARRAY ARRAY[
        'UPDATE _sqlx_migrations SET success=false WHERE false',
        'DELETE FROM _sqlx_migrations WHERE false',
        'UPDATE outbox SET kind=kind WHERE false',
        'DELETE FROM outbox WHERE false',
        'DELETE FROM journals WHERE false',
        'DELETE FROM transfers WHERE false',
        'DELETE FROM registration_credits WHERE false',
        'CREATE TABLE public.unexpected_table (id int)',
        'ALTER TABLE outbox ADD COLUMN unexpected_text text',
        'CREATE ROLE unexpected_role',
        'SELECT pg_read_file(''/run/secrets/postgres_password'',0,0)'
    ] LOOP
        BEGIN
            EXECUTE operation;
            RAISE EXCEPTION 'Unexpected privilege for %', operation;
        EXCEPTION WHEN insufficient_privilege THEN
            NULL;
        END;
    END LOOP;
    IF EXISTS (
        SELECT FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
        WHERE n.nspname='public' AND c.relkind IN ('r','v')
          AND (NOT has_table_privilege(c.oid,'SELECT')
               OR has_table_privilege(c.oid,'TRUNCATE,TRIGGER,REFERENCES'))
    ) THEN
        RAISE EXCEPTION 'Unexpected runtime relation privileges';
    END IF;
    PERFORM 1 FROM pool_members LIMIT 0 FOR UPDATE;
    PERFORM 1 FROM node_previous_certs LIMIT 0 FOR UPDATE;
    PERFORM 1 FROM console_sessions LIMIT 0 FOR UPDATE;
    PERFORM 1 FROM transfer_grants LIMIT 0 FOR SHARE;
    PERFORM 1 FROM result_rendezvous LIMIT 0 FOR UPDATE SKIP LOCKED;
    INSERT INTO result_rendezvous(transfer,node,expires,invitation)
        SELECT NULL::uuid,NULL::uuid,NULL::timestamptz,NULL::jsonb WHERE false;
    DELETE FROM result_rendezvous WHERE false;
    PERFORM 1 FROM oidc_identities LIMIT 0 FOR SHARE;
    PERFORM 1 FROM cash_authorization_gate LIMIT 0 FOR SHARE;
    INSERT INTO outbox(kind,entity,data) VALUES('test.runtime',gen_random_uuid(),'{}');
END
$test$;
ROLLBACK;
\echo PASS runtime reads and locks, append, denied schema, role, server file and history changes
