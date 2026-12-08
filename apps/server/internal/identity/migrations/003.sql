ALTER TABLE connection_grants ADD COLUMN kind text NOT NULL DEFAULT 'diagnostic'
    CHECK (kind IN ('diagnostic', 'desktop'));
ALTER TABLE connection_grants ADD COLUMN approved_at timestamptz;
ALTER TABLE connection_grants ADD COLUMN end_reason text
    CHECK (end_reason IN ('closed', 'denied', 'host_stopped'));
