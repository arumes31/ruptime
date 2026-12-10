-- API key scopes: rest_read, mcp_read, mcp_write. Existing keys keep everything they could do.
ALTER TABLE api_keys ADD COLUMN scopes TEXT[] NOT NULL DEFAULT '{rest_read,mcp_read,mcp_write}';
ALTER TABLE api_keys ALTER COLUMN scopes SET DEFAULT '{rest_read,mcp_read}';

-- Who changed what: logins, settings, API keys, sessions, MCP changes. Kept 365 days.
CREATE TABLE audit_log (
    id      BIGSERIAL PRIMARY KEY,
    time    TIMESTAMPTZ NOT NULL DEFAULT now(),
    user_id BIGINT REFERENCES users(id) ON DELETE SET NULL,
    actor   TEXT NOT NULL,
    action  TEXT NOT NULL,
    target  TEXT NOT NULL DEFAULT '',
    details JSONB NOT NULL DEFAULT '{}',
    ip      TEXT
);
CREATE INDEX audit_log_time_idx ON audit_log(time DESC);
