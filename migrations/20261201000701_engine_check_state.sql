-- State a monitor type returned in CheckResult.state (e.g. DNS last result), passed back as CheckContext.state.
ALTER TABLE monitors ADD COLUMN check_state JSONB;
