ALTER TABLE tokens DROP CONSTRAINT tokens_scope_check;
ALTER TABLE tokens ADD CHECK(scope IN ('consumer','catalog','enroll','metrics','audit'));
