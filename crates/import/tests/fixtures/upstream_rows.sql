-- A few rows of each kind for ruptime-import's test, on top of upstream_schema.sql.
-- Foreign keys off: one deliberate orphan (monitor_tag 2), as old upstream SQLite files can contain.
PRAGMA foreign_keys = OFF;

-- Accounts: hashes and the 2FA ciphertext were produced by bcryptjs and better-auth 1.7.12 itself.
-- Legacy `admin` (id 1) was migrated to better-auth `u1`, which wins; legacy `old` exists only in `user`;
-- better-auth `ops` is banned; `nopass` has no credential account. Auth secret: test-auth-secret.
INSERT INTO "user" (id, username, password, active, timezone, twofa_secret, twofa_status, twofa_last_token) VALUES
  (1, 'admin', '$2a$10$bKPFvHvA1P3/3qtHW24Fh.baz.c3QwLoDAGiHmWipdnVYhm5M06.q', 1, 'Europe/Berlin', 'JBSWY3DPEHPK3PXP', 1, '123456'),
  (2, 'old', '$2a$10$bKPFvHvA1P3/3qtHW24Fh.baz.c3QwLoDAGiHmWipdnVYhm5M06.q', 1, NULL, 'JBSWY3DPEHPK3PXP', 1, '654321'),
  (4, 'merged', '$2a$10$bKPFvHvA1P3/3qtHW24Fh.baz.c3QwLoDAGiHmWipdnVYhm5M06.q', 1, NULL, 'JBSWY3DPEHPK3PXP', 1, NULL),
  (5, 'sha', 'sha1$abcdef$1$0123456789abcdef0123456789abcdef01234567', 1, NULL, NULL, 0, NULL);
INSERT INTO better_auth_user (id, name, email, emailVerified, createdAt, updatedAt, username, twoFactorEnabled, banned) VALUES
  ('u1', 'admin', 'admin@example.com', 1, 1700000000000, 1700000000000, 'admin', 1, 0),
  ('u2', 'ops', 'ops@example.com', 1, 1700000000000, 1700000000000, 'ops', 0, 1),
  ('u3', 'nopass', 'np@example.com', 1, 1700000000000, 1700000000000, 'nopass', 0, 0),
  ('u4', 'merged', 'm@example.com', 1, 1700000000000, 1700000000000, 'merged', 0, 0);
INSERT INTO better_auth_account (id, userId, accountId, providerId, password, createdAt, updatedAt) VALUES
  ('a1', 'u1', 'u1', 'credential', '464b8648a00d3ea18090691cb24457d4:3cca67b22d2e0bf9ece607f6a1f3d900da28771ffbcd1d940f5edf3772311504a6dafd138e63b0f7b2528b7990f912f5395f22d55b89c32f8a49948cffa446e2', 1700000000000, 1700000000000),
  ('a2', 'u2', 'u2', 'credential', '464b8648a00d3ea18090691cb24457d4:3cca67b22d2e0bf9ece607f6a1f3d900da28771ffbcd1d940f5edf3772311504a6dafd138e63b0f7b2528b7990f912f5395f22d55b89c32f8a49948cffa446e2', 1700000000000, 1700000000000),
  ('a3', 'u3', 'gh-1', 'github', NULL, 1700000000000, 1700000000000);
INSERT INTO better_auth_twofactor (id, secret, backupCodes, verified, userId) VALUES
  ('t1', '6a218473b70f2fc6ea5ae08e30a3c030c107e6e7c4dacccd5ce308041fef06ace1439615af0ed944c31572a676d02e46483ecbe5c1e5c83cc84fa4f635b2595e07edee3df938cb87', '', 1, 'u1');
-- Legacy keys uk7_key-secret (owner u1), uk8_key-secret (owner lost by the 3.x user_id migration) and
-- uk10_key-secret (owner u3, not imported: the key must be skipped).
INSERT INTO api_key (id, key, name, active, user_id) VALUES
  (7, '$2a$10$18oDY9BTCrgRxZMNdpeAe.52P6il8ieg55gZvgojOyVY0JZ7HCsj2', 'ci', 1, 'u1'),
  (8, '$2a$10$18oDY9BTCrgRxZMNdpeAe.52P6il8ieg55gZvgojOyVY0JZ7HCsj2', 'old', 1, NULL),
  (10, '$2a$10$18oDY9BTCrgRxZMNdpeAe.52P6il8ieg55gZvgojOyVY0JZ7HCsj2', 'nopass-key', 1, 'u3');
-- better-auth keys store base64url(sha256(key)): k1 is the key `kuma_test_api_key`; k2 belongs to `nopass` (not imported).
INSERT INTO better_auth_apikey (id, name, key, referenceId, enabled, expiresAt, createdAt, updatedAt) VALUES
  ('k1', 'ba-key', 'FMwcY9PbenbLYtKMebumLMvqMau-4y5VzyDy53R5T90', 'u1', 1, 4102444800000, 1700000000000, 1700000000000),
  ('k2', 'orphan', 'xxxx', 'u3', 1, NULL, 1700000000000, 1700000000000);

INSERT INTO setting (key, value, type) VALUES
  ('entryPage', '"statusPage-main"', 'general'),
  ('tlsExpiryNotifyDays', '[7,14]', 'general'),
  ('serverTimezone', '"Europe/Berlin"', 'general'),
  ('disableAuth', 'true', 'general'),
  ('jwtSecret', '"secret"', NULL);

INSERT INTO proxy (id, protocol, host, port, auth, active, "default") VALUES (1, 'http', 'proxy.local', 3128, 0, 1, 1);
INSERT INTO docker_host (id, docker_daemon, docker_type, name) VALUES (1, '/var/run/docker.sock', 'socket', 'dock');
INSERT INTO remote_browser (id, name, url) VALUES (1, 'rb', 'ws://chrome:9222');

INSERT INTO monitor (id, name, type, active, interval, retry_interval, maxretries, timeout, url, parent, proxy_id,
  accepted_statuscodes_json, ignore_tls, method, body, invert_keyword, keyword, basic_auth_user, cache_bust,
  maxredirects, user_id, created_date)
VALUES (1, 'Web', 'http', 1, 30, 30, 2, 24, 'https://example.com', 4, 1, '["200-299","301"]', 1, 'POST',
  '{"a":1}', 0, 'ok', 'u', 1, 5, 'u1', '2025-01-02 03:04:05');
INSERT INTO monitor (id, name, type, active, interval, kafka_producer_brokers, kafka_producer_sasl_options,
  kafka_producer_ssl, kafka_producer_topic)
VALUES (2, 'Kafka', 'kafka-producer', 1, 60, '["k1:9092","k2:9092"]',
  '{"mechanism":"plain","username":"ku","password":"kp"}', 1, 'topic');
INSERT INTO monitor (id, name, type, active, interval, config)
VALUES (3, 'Nginx', 'system-service', 0, 60, '{"systemServiceName":"nginx"}');
INSERT INTO monitor (id, name, type, active, interval) VALUES (4, 'Group', 'group', 1, 60);
INSERT INTO monitor (id, name, type, active, interval, push_token) VALUES (5, 'Push', 'push', 1, 60, 'pushtoken123');

INSERT INTO notification (id, name, active, is_default, config)
VALUES (1, 'Disc', 1, 0, '{"name":"Disc","type":"discord","isDefault":false,"applyExisting":true,"discordWebhookUrl":"https://discord.example/hook"}');
INSERT INTO monitor_notification (id, monitor_id, notification_id) VALUES (1, 1, 1);

INSERT INTO tag (id, name, color) VALUES (1, 'prod', '#ff0000');
INSERT INTO monitor_tag (id, monitor_id, tag_id, value) VALUES (1, 1, 1, 'eu'), (2, 99, 1, 'orphan');

INSERT INTO status_page (id, slug, title, icon, theme, analytics_id, analytics_type)
VALUES (1, 'main', 'Main', '/upload/logo1.png', 'dark', 'G-1', 'google');
INSERT INTO status_page_cname (id, status_page_id, domain) VALUES (1, 1, 'status.example.com');
INSERT INTO "group" (id, name, public, weight, status_page_id) VALUES (1, 'Services', 1, 1, 1);
INSERT INTO monitor_group (id, monitor_id, group_id, weight, send_url) VALUES (1, 1, 1, 1, 1);
INSERT INTO incident (id, title, content, style, pin, active, status_page_id) VALUES (1, 'Outage', 'x', 'danger', 0, 1, 1);

INSERT INTO maintenance (id, title, description, strategy, start_date, start_time, end_time, weekdays, timezone)
VALUES (1, 'Weekly', '', 'recurring-weekday', '2026-07-01 10:00:00', '10:00:00', '11:00', '[1,0]', 'Europe/Berlin');
INSERT INTO maintenance (id, title, description, strategy, cron, duration, timezone)
VALUES (2, 'Nightly', '', 'cron', '0 3 * * *', 5400, 'UTC');
INSERT INTO monitor_maintenance (id, monitor_id, maintenance_id) VALUES (1, 1, 1);
INSERT INTO maintenance_status_page (id, status_page_id, maintenance_id) VALUES (1, 1, 1);

-- Two beats in the last 24 h, one old important beat (kept), one old normal beat (dropped).
INSERT INTO heartbeat (id, important, monitor_id, status, msg, time, ping, duration) VALUES
  (1, 1, 1, 1, 'up', strftime('%Y-%m-%d %H:%M:%f', 'now'), 12, 30),
  (2, 0, 1, 1, '', strftime('%Y-%m-%d %H:%M:%f', 'now', '-1 hours'), 15, 30),
  (3, 1, 1, 0, 'down', strftime('%Y-%m-%d %H:%M:%f', 'now', '-3 days'), NULL, 30),
  (4, 0, 1, 0, 'old', strftime('%Y-%m-%d %H:%M:%f', 'now', '-3 days', '+1 minutes'), NULL, 30);

INSERT INTO stat_minutely (monitor_id, timestamp, ping, up, down, ping_min, ping_max) VALUES (1, 1700000040, 12.5, 1, 0, 12, 13);
INSERT INTO stat_hourly (monitor_id, timestamp, ping, up, down, ping_min, ping_max, extras) VALUES (1, 1699999200, 12.5, 60, 0, 10, 20, '{"x":1}');
INSERT INTO stat_daily (monitor_id, timestamp, ping, up, down, ping_min, ping_max) VALUES (1, 1699920000, 12.5, 1440, 2, 10, 30);

INSERT INTO monitor_tls_info (id, monitor_id, info_json) VALUES (1, 1,
  '{"valid":true,"certInfo":{"subject":{"CN":"example.com"},"issuer":{"C":"US","CN":"Test CA"},"subjectaltname":"DNS:example.com, DNS:www.example.com","validFrom":"Jan  1 00:00:00 2026 GMT","validTo":"Jan  5 00:00:00 2027 GMT","daysRemaining":30,"fingerprint256":"AA:AA","certType":"server","issuerCertificate":{"subject":{"C":"US","CN":"Test CA"},"issuer":{"C":"US","CN":"Test CA"},"validTo":"Jan  1 00:00:00 2036 GMT","daysRemaining":3000,"fingerprint256":"BB:BB","certType":"self-signed","issuerCertificate":{"fingerprint256":"BB:BB"}}}}');
