-- Keep the flag for older clients that decide whether to enable LiveKit E2EE from it.
UPDATE channels SET e2ee = TRUE WHERE NOT e2ee;
ALTER TABLE channels ALTER COLUMN e2ee SET DEFAULT TRUE;
ALTER TABLE channels ADD CONSTRAINT encrypted_media_required CHECK (e2ee);
