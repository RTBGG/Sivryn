ALTER TABLE sessions ADD COLUMN public_id UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    ADD COLUMN last_active TIMESTAMPTZ,
    ADD COLUMN platform TEXT,
    ADD COLUMN device_id UUID REFERENCES devices(id) ON DELETE SET NULL;
