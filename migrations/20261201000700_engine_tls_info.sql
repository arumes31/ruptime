-- Latest TLS certificate info per monitor (upstream monitor_tls_info). Written by ruptime-engine.
CREATE TABLE monitor_tls_info (
    monitor_id     BIGINT PRIMARY KEY REFERENCES monitors(id) ON DELETE CASCADE,
    valid          BOOLEAN NOT NULL,
    valid_to       TIMESTAMPTZ,
    days_remaining BIGINT,
    subject        TEXT,
    issuer         TEXT,
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);
