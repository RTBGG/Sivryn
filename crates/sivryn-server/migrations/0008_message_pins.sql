CREATE TABLE message_pins (
    message_id UUID PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    channel_id UUID NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    pinned_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX message_pins_by_channel ON message_pins(channel_id, pinned_at DESC);
