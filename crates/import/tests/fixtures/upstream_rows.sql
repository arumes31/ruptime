-- A few rows of each kind for ruptime-import's test, on top of upstream_schema.sql.
-- Foreign keys off: one deliberate orphan (monitor_tag 2), as old upstream SQLite files can contain.
PRAGMA foreign_keys = OFF;

INSERT INTO better_auth_user (id, name, email, emailVerified, createdAt, updatedAt, username)
VALUES ('u1', 'admin', 'admin@example.com', 1, 1700000000000, 1700000000000, 'admin');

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
