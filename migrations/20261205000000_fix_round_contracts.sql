-- Fix round 2026-12-05 (parity audit): columns behind the new core fields.
ALTER TABLE heartbeats ADD COLUMN response TEXT;
ALTER TABLE proxies ADD COLUMN active BOOLEAN NOT NULL DEFAULT TRUE;

ALTER TABLE status_pages RENAME COLUMN google_analytics_id TO analytics_id;
ALTER TABLE status_pages
    ADD COLUMN analytics_type TEXT,
    ADD COLUMN analytics_script_url TEXT,
    ADD COLUMN rss_title TEXT,
    ADD COLUMN show_only_last_heartbeat BOOLEAN NOT NULL DEFAULT FALSE;
UPDATE status_pages SET analytics_type = 'google' WHERE analytics_id IS NOT NULL AND analytics_id <> '';

-- Certificate chain (Vec<CertInfo> as JSON, leaf first) and leaf fingerprint.
ALTER TABLE monitor_tls_info
    ADD COLUMN fingerprint256 TEXT,
    ADD COLUMN chain JSONB NOT NULL DEFAULT '[]';
