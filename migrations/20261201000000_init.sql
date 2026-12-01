-- Initial schema. Agents add new migration files (never edit this one):
-- migrations/<YYYYMMDDhhmmss>_<agent>_<what>.sql

CREATE TABLE users (
    id              BIGSERIAL PRIMARY KEY,
    username        TEXT NOT NULL UNIQUE,
    password_hash   TEXT NOT NULL,
    active          BOOLEAN NOT NULL DEFAULT TRUE,
    timezone        TEXT,
    twofa_secret    TEXT,
    twofa_enabled   BOOLEAN NOT NULL DEFAULT FALSE,
    twofa_last_token TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE sessions (
    token_hash  TEXT PRIMARY KEY,           -- sha256 hex of the cookie token
    user_id     BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at  TIMESTAMPTZ NOT NULL,
    user_agent  TEXT,
    ip          TEXT
);
CREATE INDEX sessions_user_idx ON sessions(user_id);

CREATE TABLE api_keys (
    id           BIGSERIAL PRIMARY KEY,
    user_id      BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    key_hash     TEXT NOT NULL,             -- argon2 hash of the secret part
    active       BOOLEAN NOT NULL DEFAULT TRUE,
    expires      TIMESTAMPTZ,
    created_date TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value JSONB NOT NULL
);

CREATE TABLE proxies (
    id          BIGSERIAL PRIMARY KEY,
    user_id     BIGINT REFERENCES users(id) ON DELETE SET NULL,
    protocol    TEXT NOT NULL,
    host        TEXT NOT NULL,
    port        INT NOT NULL,
    auth        BOOLEAN NOT NULL DEFAULT FALSE,
    username    TEXT,
    password    TEXT,
    is_default  BOOLEAN NOT NULL DEFAULT FALSE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE docker_hosts (
    id            BIGSERIAL PRIMARY KEY,
    user_id       BIGINT REFERENCES users(id) ON DELETE SET NULL,
    name          TEXT NOT NULL,
    docker_type   TEXT NOT NULL,
    docker_daemon TEXT NOT NULL
);

CREATE TABLE remote_browsers (
    id      BIGSERIAL PRIMARY KEY,
    user_id BIGINT REFERENCES users(id) ON DELETE SET NULL,
    name    TEXT NOT NULL,
    url     TEXT NOT NULL
);

CREATE TABLE monitors (
    id                   BIGSERIAL PRIMARY KEY,
    user_id              BIGINT REFERENCES users(id) ON DELETE SET NULL,
    parent_id            BIGINT REFERENCES monitors(id) ON DELETE SET NULL,
    name                 TEXT NOT NULL,
    description          TEXT,
    type                 TEXT NOT NULL,
    active               BOOLEAN NOT NULL DEFAULT TRUE,
    interval             INT NOT NULL DEFAULT 60,
    retry_interval       INT NOT NULL DEFAULT 60,
    resend_interval      INT NOT NULL DEFAULT 0,
    max_retries          INT NOT NULL DEFAULT 0,
    timeout              DOUBLE PRECISION NOT NULL DEFAULT 48,
    upside_down          BOOLEAN NOT NULL DEFAULT FALSE,
    url                  TEXT,
    hostname             TEXT,
    port                 INT,
    weight               INT NOT NULL DEFAULT 2000,
    proxy_id             BIGINT REFERENCES proxies(id) ON DELETE SET NULL,
    docker_host_id       BIGINT REFERENCES docker_hosts(id) ON DELETE SET NULL,
    remote_browser_id    BIGINT REFERENCES remote_browsers(id) ON DELETE SET NULL,
    push_token           TEXT UNIQUE,
    accepted_statuscodes JSONB NOT NULL DEFAULT '["200-299"]',
    ignore_tls           BOOLEAN NOT NULL DEFAULT FALSE,
    expiry_notification  BOOLEAN NOT NULL DEFAULT FALSE,
    conditions           JSONB NOT NULL DEFAULT '[]',
    config               JSONB NOT NULL DEFAULT '{}',
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX monitors_parent_idx ON monitors(parent_id);

CREATE TABLE notifications (
    id         BIGSERIAL PRIMARY KEY,
    user_id    BIGINT REFERENCES users(id) ON DELETE SET NULL,
    name       TEXT NOT NULL,
    provider   TEXT NOT NULL,
    config     JSONB NOT NULL DEFAULT '{}',
    active     BOOLEAN NOT NULL DEFAULT TRUE,
    is_default BOOLEAN NOT NULL DEFAULT FALSE
);

CREATE TABLE monitor_notifications (
    monitor_id      BIGINT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    notification_id BIGINT NOT NULL REFERENCES notifications(id) ON DELETE CASCADE,
    PRIMARY KEY (monitor_id, notification_id)
);

CREATE TABLE heartbeats (
    id          BIGSERIAL PRIMARY KEY,
    monitor_id  BIGINT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    status      SMALLINT NOT NULL,
    msg         TEXT NOT NULL DEFAULT '',
    time        TIMESTAMPTZ NOT NULL,
    ping        DOUBLE PRECISION,
    duration    INT NOT NULL DEFAULT 0,
    important   BOOLEAN NOT NULL DEFAULT FALSE,
    retries     INT NOT NULL DEFAULT 0,
    down_count  INT NOT NULL DEFAULT 0
);
CREATE INDEX heartbeats_monitor_time_idx ON heartbeats(monitor_id, time DESC);
CREATE INDEX heartbeats_important_idx ON heartbeats(monitor_id, important, time DESC) WHERE important;

-- Aggregated stats (upstream stat_minutely / stat_hourly / stat_daily). timestamp = bucket start, unix seconds.
CREATE TABLE stat_minutely (
    monitor_id  BIGINT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    timestamp   BIGINT NOT NULL,
    up          INT NOT NULL DEFAULT 0,
    down        INT NOT NULL DEFAULT 0,
    ping        DOUBLE PRECISION,
    ping_min    DOUBLE PRECISION,
    ping_max    DOUBLE PRECISION,
    extras      JSONB,
    PRIMARY KEY (monitor_id, timestamp)
);
CREATE TABLE stat_hourly (LIKE stat_minutely INCLUDING ALL);
ALTER TABLE stat_hourly ADD FOREIGN KEY (monitor_id) REFERENCES monitors(id) ON DELETE CASCADE;
CREATE TABLE stat_daily (LIKE stat_minutely INCLUDING ALL);
ALTER TABLE stat_daily ADD FOREIGN KEY (monitor_id) REFERENCES monitors(id) ON DELETE CASCADE;

CREATE TABLE tags (
    id         BIGSERIAL PRIMARY KEY,
    name       TEXT NOT NULL,
    color      TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE monitor_tags (
    id         BIGSERIAL PRIMARY KEY,
    monitor_id BIGINT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    tag_id     BIGINT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    value      TEXT NOT NULL DEFAULT ''
);

CREATE TABLE maintenance (
    id             BIGSERIAL PRIMARY KEY,
    user_id        BIGINT REFERENCES users(id) ON DELETE SET NULL,
    title          TEXT NOT NULL,
    description    TEXT NOT NULL DEFAULT '',
    strategy       TEXT NOT NULL,
    active         BOOLEAN NOT NULL DEFAULT TRUE,
    start_date     TIMESTAMPTZ,
    end_date       TIMESTAMPTZ,
    start_time     TEXT,
    end_time       TEXT,
    weekdays       JSONB NOT NULL DEFAULT '[]',
    days_of_month  JSONB NOT NULL DEFAULT '[]',
    interval_day   INT,
    cron           TEXT,
    duration       INT,
    timezone       TEXT,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE monitor_maintenance (
    monitor_id     BIGINT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    maintenance_id BIGINT NOT NULL REFERENCES maintenance(id) ON DELETE CASCADE,
    PRIMARY KEY (monitor_id, maintenance_id)
);

CREATE TABLE status_pages (
    id                      BIGSERIAL PRIMARY KEY,
    slug                    TEXT NOT NULL UNIQUE,
    title                   TEXT NOT NULL,
    description             TEXT,
    icon                    TEXT,
    theme                   TEXT NOT NULL DEFAULT 'auto',
    published               BOOLEAN NOT NULL DEFAULT TRUE,
    show_tags               BOOLEAN NOT NULL DEFAULT FALSE,
    show_powered_by         BOOLEAN NOT NULL DEFAULT TRUE,
    show_certificate_expiry BOOLEAN NOT NULL DEFAULT FALSE,
    footer_text             TEXT,
    custom_css              TEXT,
    google_analytics_id     TEXT,
    auto_refresh_interval   INT NOT NULL DEFAULT 300,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    modified_at             TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE status_page_domains (
    id             BIGSERIAL PRIMARY KEY,
    status_page_id BIGINT NOT NULL REFERENCES status_pages(id) ON DELETE CASCADE,
    domain         TEXT NOT NULL UNIQUE
);

CREATE TABLE status_page_groups (
    id             BIGSERIAL PRIMARY KEY,
    status_page_id BIGINT NOT NULL REFERENCES status_pages(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    weight         INT NOT NULL DEFAULT 0,
    public         BOOLEAN NOT NULL DEFAULT TRUE
);

CREATE TABLE status_page_group_monitors (
    id         BIGSERIAL PRIMARY KEY,
    group_id   BIGINT NOT NULL REFERENCES status_page_groups(id) ON DELETE CASCADE,
    monitor_id BIGINT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    weight     INT NOT NULL DEFAULT 0,
    send_url   BOOLEAN NOT NULL DEFAULT FALSE,
    custom_url TEXT
);

CREATE TABLE maintenance_status_pages (
    status_page_id BIGINT NOT NULL REFERENCES status_pages(id) ON DELETE CASCADE,
    maintenance_id BIGINT NOT NULL REFERENCES maintenance(id) ON DELETE CASCADE,
    PRIMARY KEY (status_page_id, maintenance_id)
);

CREATE TABLE incidents (
    id                BIGSERIAL PRIMARY KEY,
    status_page_id    BIGINT NOT NULL REFERENCES status_pages(id) ON DELETE CASCADE,
    title             TEXT NOT NULL,
    content           TEXT NOT NULL DEFAULT '',
    style             TEXT NOT NULL DEFAULT 'primary',
    pin               BOOLEAN NOT NULL DEFAULT TRUE,
    resolved          BOOLEAN NOT NULL DEFAULT FALSE,
    created_date      TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_updated_date TIMESTAMPTZ
);

-- Cert / domain expiry notification de-duplication (upstream notification_sent_history).
CREATE TABLE notification_sent_history (
    id         BIGSERIAL PRIMARY KEY,
    type       TEXT NOT NULL,
    monitor_id BIGINT NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    days       INT NOT NULL,
    UNIQUE (type, monitor_id, days)
);

CREATE TABLE domain_expiry (
    id          BIGSERIAL PRIMARY KEY,
    domain      TEXT NOT NULL UNIQUE,
    expiry      TIMESTAMPTZ,
    last_check  TIMESTAMPTZ,
    last_error  TEXT
);
