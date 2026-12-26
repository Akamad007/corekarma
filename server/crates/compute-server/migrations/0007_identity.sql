CREATE TABLE oidc_identities (
 issuer text NOT NULL, subject text NOT NULL,account uuid NOT NULL REFERENCES accounts,PRIMARY KEY(issuer,subject)
);
CREATE TABLE node_previous_certs (
 fingerprint text PRIMARY KEY,node uuid NOT NULL REFERENCES nodes,expires timestamptz NOT NULL
);
