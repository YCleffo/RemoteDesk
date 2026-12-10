ALTER TABLE devices ADD COLUMN installation_hash bytea
    CHECK (installation_hash IS NULL OR octet_length(installation_hash) = 32);
ALTER TABLE devices ADD CONSTRAINT device_installation_unique UNIQUE (account_id, installation_hash);
ALTER TABLE auth_sessions ADD COLUMN local_device_id uuid;
ALTER TABLE auth_sessions ADD CONSTRAINT session_local_device_fk
    FOREIGN KEY (local_device_id, account_id) REFERENCES devices(id, account_id)
    ON DELETE SET NULL (local_device_id);
ALTER TABLE connection_grants ADD COLUMN hidden_at timestamptz;
