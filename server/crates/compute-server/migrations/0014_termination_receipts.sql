ALTER TABLE attempt_evidence DROP CONSTRAINT attempt_evidence_kind_check;
ALTER TABLE attempt_evidence ADD CHECK(kind IN ('dispatch','execution','validation','termination'));
