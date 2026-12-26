-- Shared by the grant transaction and both serving profiles. Check effective
-- privileges, including PUBLIC grants, before committing or binding HTTPS.
SELECT current_schema()='public' AND session_user=current_user
   AND CASE $1::text
       WHEN 'grant' THEN current_user <> r.rolname
       WHEN 'external' THEN current_user = r.rolname
       WHEN 'container' THEN current_user = r.rolname AND current_database()='pool'
       ELSE false
   END
   AND r.rolcanlogin
   AND NOT (r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls)
   AND NOT EXISTS (SELECT FROM pg_catalog.pg_auth_members m WHERE m.member = r.oid)
   AND has_database_privilege(r.oid, current_database(), 'CONNECT')
   AND NOT has_database_privilege(r.oid, current_database(), 'CREATE,TEMPORARY')
   AND has_schema_privilege(r.oid, 'public', 'USAGE')
   AND NOT has_schema_privilege(r.oid, 'public', 'CREATE')
   AND NOT EXISTS (
       SELECT FROM unnest(ARRAY['_sqlx_migrations','outbox','journals','transfers','registration_credits','admin_credit_grants']) t(name)
       WHERE has_table_privilege(r.oid, t.name, 'DELETE,TRUNCATE,TRIGGER')
          OR has_any_column_privilege(r.oid, t.name, 'UPDATE')
          OR NOT has_table_privilege(r.oid, t.name, 'SELECT')
   )
   AND NOT has_any_column_privilege(r.oid, '_sqlx_migrations', 'INSERT')
   AND has_table_privilege(r.oid, 'outbox', 'INSERT')
FROM pg_catalog.pg_roles r WHERE r.rolname = 'pool_runtime'
