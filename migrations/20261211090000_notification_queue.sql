-- Notifications whose send failed, retried with backoff by the engine for up to a day.
CREATE TABLE notification_queue (
    id              BIGSERIAL PRIMARY KEY,
    notification_id BIGINT NOT NULL REFERENCES notifications(id) ON DELETE CASCADE,
    monitor_id      BIGINT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    heartbeat_id    BIGINT,
    msg             TEXT NOT NULL,
    -- The heartbeat message as sent (flap notices change it), restored on retry.
    heartbeat_msg   TEXT,
    attempts        INT NOT NULL DEFAULT 1,
    last_error      TEXT NOT NULL DEFAULT '',
    next_try        TIMESTAMPTZ NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX notification_queue_next_try_idx ON notification_queue(next_try);
