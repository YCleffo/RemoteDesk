ALTER TABLE auth_sessions ADD CONSTRAINT auth_session_owner_unique UNIQUE(id, account_id);
ALTER TABLE devices ADD CONSTRAINT device_owner_unique UNIQUE(id, account_id);
ALTER TABLE connection_grants ADD CONSTRAINT grant_session_owner_fk FOREIGN KEY(auth_session_id, account_id) REFERENCES auth_sessions(id, account_id);
ALTER TABLE connection_grants ADD CONSTRAINT grant_device_owner_fk FOREIGN KEY(device_id, account_id) REFERENCES devices(id, account_id);
ALTER TABLE enrollments ADD COLUMN auth_session_id uuid;
UPDATE enrollments SET revoked_at=now() WHERE used_at IS NULL AND revoked_at IS NULL;
ALTER TABLE enrollments ADD CONSTRAINT enrollment_session_owner_fk FOREIGN KEY(auth_session_id, account_id) REFERENCES auth_sessions(id, account_id);
ALTER TABLE enrollments ADD CONSTRAINT enrollment_session_required CHECK(auth_session_id IS NOT NULL OR revoked_at IS NOT NULL OR used_at IS NOT NULL);
CREATE INDEX enrollments_session_idx ON enrollments(auth_session_id);
