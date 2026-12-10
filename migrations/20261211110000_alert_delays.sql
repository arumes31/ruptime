-- Per monitor/channel link: alert only when the monitor is still down after `delay_minutes`
-- (escalation = a second channel with a longer delay). `alerted_down_id` is the important DOWN beat
-- of the outage this channel was alerted about; recoveries go only to alerted channels.
ALTER TABLE monitor_notifications
    ADD COLUMN delay_minutes INT NOT NULL DEFAULT 0 CHECK (delay_minutes BETWEEN 0 AND 10080),
    ADD COLUMN alerted_down_id BIGINT;

-- Monitors that are down right now already alerted every channel.
UPDATE monitor_notifications mn SET alerted_down_id = h.id
FROM (
    SELECT DISTINCT ON (monitor_id) monitor_id, id, status
    FROM heartbeats WHERE important ORDER BY monitor_id, time DESC, id DESC
) h
WHERE h.monitor_id = mn.monitor_id AND h.status = 0;
