-- state/core.sqlite, user_version 3 -> 4: partial indexes for boot recovery (`ops` inProgress
-- sweep) and recoverable `park_checkpoints` ordering without scanning terminal rows.
CREATE INDEX IF NOT EXISTS ops_in_progress ON ops(state) WHERE state = 'inProgress';
CREATE INDEX IF NOT EXISTS park_checkpoints_recoverable
    ON park_checkpoints(updated_at_ms ASC, checkpoint_id ASC)
    WHERE state != 'terminal';

PRAGMA user_version = 4;
