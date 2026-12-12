-- Opt-in notices to the channels of a window's monitors: before it starts (with an .ics invite) and
-- when it is over. One row per announced window, claimed by insert, so a notice goes out once.
ALTER TABLE maintenance ADD COLUMN notify BOOLEAN NOT NULL DEFAULT false;
CREATE TABLE maintenance_notices (
    maintenance_id BIGINT NOT NULL REFERENCES maintenance(id) ON DELETE CASCADE,
    slot_start TIMESTAMPTZ NOT NULL,
    slot_end TIMESTAMPTZ NOT NULL,
    ended_at TIMESTAMPTZ,
    PRIMARY KEY (maintenance_id, slot_start)
);

-- Retries keep the kind of an engine-written notice (flapping, stable, slow, fast).
ALTER TABLE notification_queue ADD COLUMN notice TEXT;
