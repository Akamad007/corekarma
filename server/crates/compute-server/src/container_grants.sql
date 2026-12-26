-- Run as the owner of a dedicated stock Compose cluster. No client-provided
-- SQL identifiers, password literals in the client query or persistent defaults.
-- pg_catalog is implicitly first. Make public the current application schema
-- for the subsequent grant audit and keep temporary relations last.
SET LOCAL search_path = public, pg_temp;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15s';
SET LOCAL password_encryption = 'scram-sha-256';
SELECT pg_advisory_xact_lock(397130270911);
DO $bootstrap$
DECLARE
    secret text;
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'pool_runtime') THEN
        secret := pg_read_file('/run/secrets/runtime_password', 0, 66);
        IF length(secret) <> 65 OR secret !~ E'^[0-9a-f]{64}\n$' THEN
            RAISE EXCEPTION 'Invalid Docker runtime credential file';
        END IF;
        BEGIN
            EXECUTE format('CREATE ROLE pool_runtime LOGIN NOINHERIT PASSWORD %L', left(secret, 64));
        EXCEPTION WHEN OTHERS THEN
            RAISE EXCEPTION 'Could not create the Docker runtime login';
        END;
        COMMENT ON ROLE pool_runtime IS 'compute-pool:runtime:v1';
    END IF;
    IF NOT EXISTS (
        SELECT FROM pg_roles r WHERE r.rolname = 'pool_runtime'
          AND shobj_description(r.oid, 'pg_authid') = 'compute-pool:runtime:v1'
          AND r.rolcanlogin AND NOT r.rolinherit
          AND NOT (r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls)
          AND NOT EXISTS (SELECT FROM pg_auth_members m WHERE r.oid IN (m.member, m.roleid))
          AND NOT EXISTS (SELECT FROM pg_shdepend d WHERE d.refclassid = 'pg_authid'::regclass
                          AND d.refobjid = r.oid AND d.deptype = 'o')
    ) THEN
        RAISE EXCEPTION 'Refusing unexpected pool_runtime role, memberships or ownership';
    END IF;
END
$bootstrap$;

REVOKE CREATE ON SCHEMA public FROM PUBLIC;
REVOKE TEMPORARY ON DATABASE pool FROM PUBLIC;
GRANT CONNECT ON DATABASE pool TO pool_runtime;
GRANT USAGE ON SCHEMA public TO pool_runtime;
