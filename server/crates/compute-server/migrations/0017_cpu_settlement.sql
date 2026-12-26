CREATE TABLE cpu_tariff_carry (
    consumer uuid NOT NULL REFERENCES accounts,
    provider uuid NOT NULL REFERENCES accounts,
    asset text NOT NULL CHECK (asset IN ('contribution','purchased-usd')),
    remainder bigint NOT NULL CHECK (remainder >= 0 AND remainder < 1000000),
    PRIMARY KEY (consumer, provider, asset),
    CHECK (consumer <> provider)
);

ALTER TABLE attempt_evidence DROP CONSTRAINT attempt_evidence_kind_check;
ALTER TABLE attempt_evidence ADD CHECK (kind IN ('dispatch','execution','validation','termination','cpu-settlement'));
