CREATE TABLE gpu_memory_failures (
  attempt uuid PRIMARY KEY REFERENCES attempts(id),
  gpu_uuid text NOT NULL,
  vram_gib integer NOT NULL CHECK (vram_gib > 0),
  usable_vram_mib integer NOT NULL CHECK (usable_vram_mib > 0),
  cpu_us bigint CHECK (cpu_us >= 0),
  gpu_coverage_us bigint NOT NULL CHECK (gpu_coverage_us >= 0),
  gpu_active_pct_us bigint NOT NULL CHECK (gpu_active_pct_us >= 0),
  proof jsonb NOT NULL,
  recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE TRIGGER immutable_gpu_memory_failures
  BEFORE UPDATE OR DELETE ON gpu_memory_failures
  FOR EACH ROW EXECUTE FUNCTION immutable_rows();

ALTER TABLE tasks ADD COLUMN gpu_retry jsonb;

CREATE FUNCTION gpu_memory_failure_detail(p_attempt uuid) RETURNS jsonb
LANGUAGE sql STABLE AS $$
  SELECT jsonb_build_object(
    'code','gpu_memory_exhausted','attempt',f.attempt,'recorded_at',f.recorded_at,
    'vram_gib',f.vram_gib,'usable_vram_mib',f.usable_vram_mib,
    'cpu_us',f.cpu_us,'gpu_coverage_us',f.gpu_coverage_us,'gpu_active_pct_us',f.gpu_active_pct_us,
    'asset',a.manifest#>>'{quote,asset}',
    'charge_base_units',COALESCE(h.charged,0)::text,
    'billing_status',COALESCE(h.state,'owner')
  ) || COALESCE((SELECT e.data FROM outbox e
                 WHERE e.entity=f.attempt AND e.kind='attempt.gpu_memory_exhausted'
                 ORDER BY e.id LIMIT 1),'{}'::jsonb)
  FROM gpu_memory_failures f JOIN attempts a ON a.id=f.attempt
  LEFT JOIN holds h ON h.attempt=f.attempt WHERE f.attempt=p_attempt
$$;
