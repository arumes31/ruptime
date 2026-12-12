-- Single-use links in DOWN alerts that pause a monitor or silence it for a while (stored hashed).
CREATE TABLE pause_links (
    token_hash TEXT PRIMARY KEY,
    monitor_id BIGINT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ
);
CREATE INDEX pause_links_expires_idx ON pause_links (expires_at);
