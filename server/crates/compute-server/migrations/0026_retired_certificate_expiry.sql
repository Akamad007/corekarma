CREATE INDEX node_previous_certs_by_expiry ON node_previous_certs(expires, fingerprint);
