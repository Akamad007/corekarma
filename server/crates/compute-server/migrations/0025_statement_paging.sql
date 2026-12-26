CREATE INDEX jobs_by_tenant_history ON jobs(tenant,created DESC,id DESC);
CREATE INDEX nodes_by_owner ON nodes(owner_id,id);
