-- The original message remains the receipt for a retried send. Older clients
-- omit the key and continue to create independent messages.
ALTER TABLE messages ADD COLUMN request_id UUID;
CREATE UNIQUE INDEX messages_request
    ON messages (channel_id, author_id, sender_device_id, request_id)
    WHERE request_id IS NOT NULL;
