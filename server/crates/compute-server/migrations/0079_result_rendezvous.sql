CREATE TABLE result_rendezvous (
    transfer uuid PRIMARY KEY REFERENCES transfer_grants(id),
    node uuid NOT NULL REFERENCES nodes(id),
    expires timestamptz NOT NULL,
    invitation jsonb NOT NULL
);

CREATE INDEX result_rendezvous_node_expiry ON result_rendezvous(node, expires, transfer);
CREATE INDEX result_rendezvous_expiry ON result_rendezvous(expires, transfer);
