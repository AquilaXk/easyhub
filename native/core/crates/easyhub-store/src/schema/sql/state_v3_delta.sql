-- state/core.sqlite, user_version 2 -> 3: scoped Park/Wake checkpoint FSM for long-running
-- background DAG workflows and long ask_user / handoff_user waits, plus idempotent memos.
CREATE TABLE park_checkpoints (
    checkpoint_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('dag','ask_user','handoff_user')),
    state TEXT NOT NULL CHECK (state IN ('pending','running','sleeping','waiting','completing','terminal')),
    wake_at_ms INTEGER,
    wait_signals_json TEXT NOT NULL DEFAULT '[]',
    payload_json TEXT NOT NULL DEFAULT '{}',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    generation INTEGER NOT NULL DEFAULT 1
) WITHOUT ROWID;
CREATE INDEX park_checkpoints_state ON park_checkpoints(state, wake_at_ms);

-- Idempotent step/node execution memos keyed by (checkpoint_id, memo_key).
CREATE TABLE memos (
    checkpoint_id TEXT NOT NULL,
    memo_key TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL,
    PRIMARY KEY (checkpoint_id, memo_key)
) WITHOUT ROWID;

PRAGMA user_version = 3;
