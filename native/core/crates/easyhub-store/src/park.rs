//! Scoped Park/Wake checkpoint state machine and idempotent `memos` persistence on
//! `state/core.sqlite` ([`crate::state::CoreState`]).
//!
//! Intentionally scoped to long-running background DAG executions and long `ask_user` /
//! `handoff_user` waits (never ordinary conversation turns, which stay on session logs).
//! Every state transition is validated against an exhaustive transition table and all wait
//! signal lists and JSON payloads enforce explicit Fail-Closed byte/count ceilings.
#![allow(clippy::disallowed_types, reason = "easyhub-store is the sanctioned home of rusqlite")]

use std::fmt;

use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::Transaction;
use rusqlite::params;

use crate::sqlite::DbError;

// WHY: Bounds waiting signal fan-in per parked checkpoint against memory/JSON blowup.
pub const MAX_PARK_WAIT_SIGNALS: usize = 64;
// WHY: Bounds individual signal name length.
pub const MAX_PARK_SIGNAL_NAME_BYTES: usize = 128;
// WHY: Bounds checkpoint state payload JSON (64 KiB) so SQLite rows stay compact and predictable.
pub const MAX_PARK_PAYLOAD_BYTES: usize = 64 * 1024;
// WHY: Bounds individual idempotent memo payload JSON (64 KiB).
pub const MAX_MEMO_PAYLOAD_BYTES: usize = 64 * 1024;
// WHY: Caps total memo entries per checkpoint against unbounded table growth.
pub const MAX_MEMOS_PER_CHECKPOINT: usize = 512;
// WHY: Bounds checkpoint and memo identifier lengths.
pub const MAX_CHECKPOINT_ID_BYTES: usize = 128;
pub const MAX_MEMO_KEY_BYTES: usize = 128;

/// Scoped workload kinds permitted to use the Park/Wake checkpoint store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParkKind {
    Dag,
    AskUser,
    HandoffUser,
}

impl ParkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dag => "dag",
            Self::AskUser => "ask_user",
            Self::HandoffUser => "handoff_user",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "dag" => Some(Self::Dag),
            "ask_user" => Some(Self::AskUser),
            "handoff_user" => Some(Self::HandoffUser),
            _ => None,
        }
    }
}

/// Explicit Park/Wake checkpoint lifecycle states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParkState {
    Pending,
    Running,
    Sleeping,
    Waiting,
    Completing,
    Terminal,
}

impl ParkState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Sleeping => "sleeping",
            Self::Waiting => "waiting",
            Self::Completing => "completing",
            Self::Terminal => "terminal",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "sleeping" => Some(Self::Sleeping),
            "waiting" => Some(Self::Waiting),
            "completing" => Some(Self::Completing),
            "terminal" => Some(Self::Terminal),
            _ => None,
        }
    }
}

/// Exhaustive FSM transition check across all 36 `(from, to)` pairs (no wildcard catch-alls).
pub fn can_transition(from: ParkState, to: ParkState) -> bool {
    match (from, to) {
        (ParkState::Pending, ParkState::Running | ParkState::Terminal) => true,
        (ParkState::Pending, ParkState::Pending | ParkState::Sleeping | ParkState::Waiting | ParkState::Completing) => false,

        (ParkState::Running, ParkState::Sleeping | ParkState::Waiting | ParkState::Completing | ParkState::Terminal) => true,
        (ParkState::Running, ParkState::Pending | ParkState::Running) => false,

        (ParkState::Sleeping, ParkState::Running | ParkState::Terminal) => true,
        (ParkState::Sleeping, ParkState::Pending | ParkState::Sleeping | ParkState::Waiting | ParkState::Completing) => false,

        (ParkState::Waiting, ParkState::Running | ParkState::Terminal) => true,
        (ParkState::Waiting, ParkState::Pending | ParkState::Sleeping | ParkState::Waiting | ParkState::Completing) => false,

        (ParkState::Completing, ParkState::Terminal | ParkState::Running) => true,
        (ParkState::Completing, ParkState::Pending | ParkState::Sleeping | ParkState::Waiting | ParkState::Completing) => false,

        (
            ParkState::Terminal,
            ParkState::Pending | ParkState::Running | ParkState::Sleeping | ParkState::Waiting | ParkState::Completing | ParkState::Terminal,
        ) => false,
    }
}

/// Action a restarted daemon should take for a non-terminal checkpoint loaded at boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    /// Checkpoint was created but never started.
    StartPending,
    /// Previous daemon exited while executing or completing; resume using idempotent `memos`.
    ResumeInterrupted,
    /// Re-arm timer wakeup at `wake_at_ms` (or wake immediately if already due).
    ReArmSleep,
    /// Continue waiting for external signal (`ask_user` / `handoff_user` / child DAG signal).
    AwaitSignal,
}

impl ParkState {
    /// Classifies how a restarted daemon recovers a checkpoint in this state (`None` for `Terminal`).
    pub fn recovery_action(self) -> Option<RecoveryAction> {
        match self {
            Self::Pending => Some(RecoveryAction::StartPending),
            Self::Running | Self::Completing => Some(RecoveryAction::ResumeInterrupted),
            Self::Sleeping => Some(RecoveryAction::ReArmSleep),
            Self::Waiting => Some(RecoveryAction::AwaitSignal),
            Self::Terminal => None,
        }
    }
}

/// Fail-closed validation and persistence errors for Park/Wake checkpoints and memos.
#[derive(Debug)]
pub enum ParkError {
    InvalidId(&'static str),
    InvalidSignal(&'static str),
    InvalidPayload(&'static str),
    TooManyWaitSignals { count: usize, max: usize },
    PayloadTooLarge { bytes: usize, max: usize },
    MemoLimitExceeded { max: usize },
    MissingWakeDeadline,
    MissingWaitSignals,
    InvalidTransition { from: ParkState, to: ParkState },
    SignalNotAwaited { checkpoint_id: String, signal: String },
    NotFound(String),
    AlreadyExists(String),
    GenerationMismatch { expected: i64, actual: i64 },
    CorruptRow(String),
    Db(DbError),
}

impl fmt::Display for ParkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId(msg) => write!(f, "invalid checkpoint or memo id: {msg}"),
            Self::InvalidSignal(msg) => write!(f, "invalid wait signal: {msg}"),
            Self::InvalidPayload(msg) => write!(f, "invalid JSON payload: {msg}"),
            Self::TooManyWaitSignals { count, max } => write!(f, "wait signal count {count} exceeds limit {max}"),
            Self::PayloadTooLarge { bytes, max } => write!(f, "payload size {bytes} bytes exceeds limit {max}"),
            Self::MemoLimitExceeded { max } => write!(f, "checkpoint memo count exceeds limit {max}"),
            Self::MissingWakeDeadline => f.write_str("sleeping state requires wake_at_ms"),
            Self::MissingWaitSignals => f.write_str("waiting state requires at least one wait signal"),
            Self::InvalidTransition { from, to } => write!(f, "illegal park transition: {} -> {}", from.as_str(), to.as_str()),
            Self::SignalNotAwaited { checkpoint_id, signal } => {
                write!(f, "checkpoint {checkpoint_id} is not waiting on signal {signal:?}")
            }
            Self::NotFound(id) => write!(f, "park checkpoint not found: {id}"),
            Self::AlreadyExists(id) => write!(f, "park checkpoint already exists: {id}"),
            Self::GenerationMismatch { expected, actual } => {
                write!(f, "park checkpoint generation mismatch: expected {expected}, actual {actual}")
            }
            Self::CorruptRow(msg) => write!(f, "corrupt park checkpoint row: {msg}"),
            Self::Db(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ParkError {}

impl From<DbError> for ParkError {
    fn from(err: DbError) -> Self {
        Self::Db(err)
    }
}

impl From<rusqlite::Error> for ParkError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(DbError::Sqlite(err))
    }
}

/// Persisted Park/Wake checkpoint row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkCheckpoint {
    pub checkpoint_id: String,
    pub kind: ParkKind,
    pub state: ParkState,
    pub wake_at_ms: Option<i64>,
    pub wait_signals: Vec<String>,
    pub payload_json: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub generation: i64,
}

/// Parameters for creating a new `Pending` checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewParkCheckpoint {
    pub checkpoint_id: String,
    pub kind: ParkKind,
    pub payload_json: String,
    pub now_ms: i64,
}

/// Parameters for transitioning an existing checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkTransition {
    pub checkpoint_id: String,
    pub expected_generation: i64,
    pub next_state: ParkState,
    pub wake_at_ms: Option<i64>,
    pub wait_signals: Vec<String>,
    pub payload_json: Option<String>,
    pub now_ms: i64,
}

/// One idempotent memo row belonging to a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkMemo {
    pub checkpoint_id: String,
    pub memo_key: String,
    pub payload_json: String,
    pub recorded_at_ms: i64,
}

/// Result of attempting an idempotent memo write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoPutOutcome {
    /// Newly recorded in `memos`.
    Recorded,
    /// Memo key already existed; existing payload is returned untouched.
    AlreadyRecorded(ParkMemo),
}

fn validate_key(raw: &str, max: usize, label: &'static str) -> Result<(), ParkError> {
    if raw.is_empty() || raw.len() > max || raw.bytes().any(|b| b.is_ascii_control()) {
        return Err(ParkError::InvalidId(label));
    }
    Ok(())
}

fn validate_payload(payload_json: &str, max: usize) -> Result<(), ParkError> {
    if payload_json.len() > max {
        return Err(ParkError::PayloadTooLarge { bytes: payload_json.len(), max });
    }
    serde_json::from_str::<serde_json::Value>(payload_json).map_err(|_| ParkError::InvalidPayload("payload must be valid JSON"))?;
    Ok(())
}

fn validate_wait_signals(signals: &[String]) -> Result<Vec<String>, ParkError> {
    if signals.len() > MAX_PARK_WAIT_SIGNALS {
        return Err(ParkError::TooManyWaitSignals { count: signals.len(), max: MAX_PARK_WAIT_SIGNALS });
    }
    let mut deduped = Vec::with_capacity(signals.len());
    for sig in signals {
        let trimmed = sig.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_PARK_SIGNAL_NAME_BYTES || trimmed.bytes().any(|b| b.is_ascii_control()) {
            return Err(ParkError::InvalidSignal("signal name must be non-empty bounded printable text"));
        }
        if !deduped.iter().any(|existing: &String| existing == trimmed) {
            deduped.push(trimmed.to_owned());
        }
    }
    Ok(deduped)
}

fn decode_checkpoint_row(row: &rusqlite::Row<'_>) -> Result<ParkCheckpoint, ParkError> {
    let checkpoint_id: String = row.get(0)?;
    let kind_raw: String = row.get(1)?;
    let state_raw: String = row.get(2)?;
    let wake_at_ms: Option<i64> = row.get(3)?;
    let signals_raw: String = row.get(4)?;
    let payload_json: String = row.get(5)?;
    let created_at_ms: i64 = row.get(6)?;
    let updated_at_ms: i64 = row.get(7)?;
    let generation: i64 = row.get(8)?;

    let kind = ParkKind::parse(&kind_raw).ok_or_else(|| ParkError::CorruptRow(format!("unknown kind {kind_raw:?}")))?;
    let state = ParkState::parse(&state_raw).ok_or_else(|| ParkError::CorruptRow(format!("unknown state {state_raw:?}")))?;
    let wait_signals: Vec<String> = serde_json::from_str(&signals_raw).map_err(|e| ParkError::CorruptRow(format!("bad wait_signals_json: {e}")))?;

    Ok(ParkCheckpoint { checkpoint_id, kind, state, wake_at_ms, wait_signals, payload_json, created_at_ms, updated_at_ms, generation })
}

macro_rules! checkpoint_select {
    ($suffix:literal) => {
        concat!(
            "SELECT checkpoint_id, kind, state, wake_at_ms, wait_signals_json, payload_json, created_at_ms, updated_at_ms, generation FROM park_checkpoints ",
            $suffix
        )
    };
}

const SELECT_CHECKPOINT_BY_ID: &str = checkpoint_select!("WHERE checkpoint_id = ?1");
const SELECT_RECOVERABLE_CHECKPOINTS: &str = checkpoint_select!("WHERE state != 'terminal' ORDER BY updated_at_ms ASC, checkpoint_id ASC");
const SELECT_DUE_SLEEPING_CHECKPOINTS: &str =
    checkpoint_select!("WHERE state = 'sleeping' AND wake_at_ms IS NOT NULL AND wake_at_ms <= ?1 ORDER BY wake_at_ms ASC, checkpoint_id ASC LIMIT ?2");

pub(crate) fn create_checkpoint(tx: &Transaction<'_>, new: &NewParkCheckpoint) -> Result<ParkCheckpoint, ParkError> {
    validate_key(&new.checkpoint_id, MAX_CHECKPOINT_ID_BYTES, "checkpoint_id")?;
    validate_payload(&new.payload_json, MAX_PARK_PAYLOAD_BYTES)?;
    let inserted = tx
        .prepare_cached(
            "INSERT OR IGNORE INTO park_checkpoints
             (checkpoint_id, kind, state, wake_at_ms, wait_signals_json, payload_json, created_at_ms, updated_at_ms, generation)
             VALUES (?1, ?2, 'pending', NULL, '[]', ?3, ?4, ?4, 1)",
        )?
        .execute(params![new.checkpoint_id, new.kind.as_str(), new.payload_json, new.now_ms])?;
    if inserted == 0 {
        return Err(ParkError::AlreadyExists(new.checkpoint_id.clone()));
    }
    Ok(ParkCheckpoint {
        checkpoint_id: new.checkpoint_id.clone(),
        kind: new.kind,
        state: ParkState::Pending,
        wake_at_ms: None,
        wait_signals: Vec::new(),
        payload_json: new.payload_json.clone(),
        created_at_ms: new.now_ms,
        updated_at_ms: new.now_ms,
        generation: 1,
    })
}

pub(crate) fn get_checkpoint(conn: &Connection, checkpoint_id: &str) -> Result<Option<ParkCheckpoint>, ParkError> {
    let mut stmt = conn.prepare_cached(SELECT_CHECKPOINT_BY_ID)?;
    let mut rows = stmt.query([checkpoint_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(decode_checkpoint_row(row)?)),
        None => Ok(None),
    }
}

pub(crate) fn list_recoverable_checkpoints(conn: &Connection) -> Result<Vec<(ParkCheckpoint, RecoveryAction)>, ParkError> {
    let mut stmt = conn.prepare_cached(SELECT_RECOVERABLE_CHECKPOINTS)?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let cp = decode_checkpoint_row(row)?;
        if let Some(action) = cp.state.recovery_action() {
            out.push((cp, action));
        }
    }
    Ok(out)
}

pub(crate) fn transition_checkpoint(tx: &Transaction<'_>, req: &ParkTransition) -> Result<ParkCheckpoint, ParkError> {
    validate_key(&req.checkpoint_id, MAX_CHECKPOINT_ID_BYTES, "checkpoint_id")?;
    let current = get_checkpoint(tx, &req.checkpoint_id)?.ok_or_else(|| ParkError::NotFound(req.checkpoint_id.clone()))?;
    transition_loaded(tx, current, req)
}

/// Applies `req` to an already-loaded checkpoint row without re-reading it from SQLite.
fn transition_loaded(tx: &Transaction<'_>, mut current: ParkCheckpoint, req: &ParkTransition) -> Result<ParkCheckpoint, ParkError> {
    validate_key(&req.checkpoint_id, MAX_CHECKPOINT_ID_BYTES, "checkpoint_id")?;
    debug_assert_eq!(current.checkpoint_id, req.checkpoint_id);
    if current.generation != req.expected_generation {
        return Err(ParkError::GenerationMismatch { expected: req.expected_generation, actual: current.generation });
    }
    if !can_transition(current.state, req.next_state) {
        return Err(ParkError::InvalidTransition { from: current.state, to: req.next_state });
    }

    let (wake_at_ms, wait_signals) = match req.next_state {
        ParkState::Sleeping => {
            let wake = req.wake_at_ms.ok_or(ParkError::MissingWakeDeadline)?;
            (Some(wake), Vec::new())
        }
        ParkState::Waiting => {
            let signals = validate_wait_signals(&req.wait_signals)?;
            if signals.is_empty() {
                return Err(ParkError::MissingWaitSignals);
            }
            (req.wake_at_ms, signals)
        }
        ParkState::Pending | ParkState::Running | ParkState::Completing | ParkState::Terminal => (None, Vec::new()),
    };

    if let Some(payload) = &req.payload_json {
        validate_payload(payload, MAX_PARK_PAYLOAD_BYTES)?;
        current.payload_json.clone_from(payload);
    }

    let signals_json = serde_json::to_string(&wait_signals).map_err(|e| ParkError::CorruptRow(e.to_string()))?;
    let next_generation =
        current.generation.checked_add(1).ok_or(ParkError::GenerationMismatch { expected: req.expected_generation, actual: current.generation })?;
    let updated = tx
        .prepare_cached(
            "UPDATE park_checkpoints
             SET state = ?2, wake_at_ms = ?3, wait_signals_json = ?4, payload_json = ?5, updated_at_ms = ?6, generation = ?7
             WHERE checkpoint_id = ?1 AND generation = ?8",
        )?
        .execute(params![
            req.checkpoint_id,
            req.next_state.as_str(),
            wake_at_ms,
            signals_json,
            current.payload_json,
            req.now_ms,
            next_generation,
            req.expected_generation
        ])?;
    if updated == 0 {
        return Err(ParkError::GenerationMismatch { expected: req.expected_generation, actual: current.generation });
    }

    current.state = req.next_state;
    current.wake_at_ms = wake_at_ms;
    current.wait_signals = wait_signals;
    current.updated_at_ms = req.now_ms;
    current.generation = next_generation;
    Ok(current)
}

/// Delivers an external signal (e.g. `ask_user` / `handoff_user` reply or upstream DAG completion)
/// to a `Waiting` checkpoint, transitioning it `Waiting -> Running`.
pub(crate) fn deliver_signal(
    tx: &Transaction<'_>,
    checkpoint_id: &str,
    signal: &str,
    payload_json: Option<String>,
    now_ms: i64,
) -> Result<ParkCheckpoint, ParkError> {
    let signal = signal.trim();
    if signal.is_empty() || signal.len() > MAX_PARK_SIGNAL_NAME_BYTES || signal.bytes().any(|b| b.is_ascii_control()) {
        return Err(ParkError::InvalidSignal("signal name must be non-empty bounded printable text"));
    }
    let current = get_checkpoint(tx, checkpoint_id)?.ok_or_else(|| ParkError::NotFound(checkpoint_id.to_owned()))?;
    if current.state != ParkState::Waiting {
        return Err(ParkError::InvalidTransition { from: current.state, to: ParkState::Running });
    }
    if !current.wait_signals.iter().any(|s| s == signal) {
        return Err(ParkError::SignalNotAwaited { checkpoint_id: checkpoint_id.to_owned(), signal: signal.to_owned() });
    }
    let expected_generation = current.generation;
    transition_loaded(
        tx,
        current,
        &ParkTransition {
            checkpoint_id: checkpoint_id.to_owned(),
            expected_generation,
            next_state: ParkState::Running,
            wake_at_ms: None,
            wait_signals: Vec::new(),
            payload_json,
            now_ms,
        },
    )
}

/// Wakes up to `limit` `Sleeping` checkpoints whose `wake_at_ms <= now_ms`, transitioning them `Sleeping -> Running`.
pub(crate) fn wake_due_sleeping(tx: &Transaction<'_>, now_ms: i64, limit: usize) -> Result<Vec<ParkCheckpoint>, ParkError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let due: Vec<ParkCheckpoint> = {
        let mut stmt = tx.prepare_cached(SELECT_DUE_SLEEPING_CHECKPOINTS)?;
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut rows = stmt.query(params![now_ms, limit_i64])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(decode_checkpoint_row(row)?);
        }
        out
    };
    let mut woken = Vec::with_capacity(due.len());
    for current in due {
        let checkpoint_id = current.checkpoint_id.clone();
        let expected_generation = current.generation;
        let updated = transition_loaded(
            tx,
            current,
            &ParkTransition {
                checkpoint_id,
                expected_generation,
                next_state: ParkState::Running,
                wake_at_ms: None,
                wait_signals: Vec::new(),
                payload_json: None,
                now_ms,
            },
        )?;
        woken.push(updated);
    }
    Ok(woken)
}

/// Inserts an idempotent memo for `(checkpoint_id, memo_key)`. If the key already exists,
/// leaves the stored payload untouched and returns [`MemoPutOutcome::AlreadyRecorded`].
pub(crate) fn put_memo_idempotent(
    tx: &Transaction<'_>,
    checkpoint_id: &str,
    memo_key: &str,
    payload_json: &str,
    now_ms: i64,
) -> Result<MemoPutOutcome, ParkError> {
    validate_key(checkpoint_id, MAX_CHECKPOINT_ID_BYTES, "checkpoint_id")?;
    validate_key(memo_key, MAX_MEMO_KEY_BYTES, "memo_key")?;
    validate_payload(payload_json, MAX_MEMO_PAYLOAD_BYTES)?;

    let checkpoint = get_checkpoint(tx, checkpoint_id)?.ok_or_else(|| ParkError::NotFound(checkpoint_id.to_owned()))?;
    if checkpoint.state == ParkState::Terminal {
        return Err(ParkError::InvalidTransition { from: ParkState::Terminal, to: ParkState::Terminal });
    }

    if let Some(existing) = get_memo(tx, checkpoint_id, memo_key)? {
        return Ok(MemoPutOutcome::AlreadyRecorded(existing));
    }
    let count: i64 = tx.prepare_cached("SELECT count(*) FROM memos WHERE checkpoint_id = ?1")?.query_row([checkpoint_id], |r| r.get(0))?;
    if count as usize >= MAX_MEMOS_PER_CHECKPOINT {
        return Err(ParkError::MemoLimitExceeded { max: MAX_MEMOS_PER_CHECKPOINT });
    }
    tx.prepare_cached("INSERT INTO memos (checkpoint_id, memo_key, payload_json, recorded_at_ms) VALUES (?1, ?2, ?3, ?4)")?.execute(params![
        checkpoint_id,
        memo_key,
        payload_json,
        now_ms
    ])?;
    Ok(MemoPutOutcome::Recorded)
}

pub(crate) fn get_memo(conn: &Connection, checkpoint_id: &str, memo_key: &str) -> Result<Option<ParkMemo>, ParkError> {
    Ok(conn
        .prepare_cached("SELECT checkpoint_id, memo_key, payload_json, recorded_at_ms FROM memos WHERE checkpoint_id = ?1 AND memo_key = ?2")?
        .query_row([checkpoint_id, memo_key], |r| {
            Ok(ParkMemo { checkpoint_id: r.get(0)?, memo_key: r.get(1)?, payload_json: r.get(2)?, recorded_at_ms: r.get(3)? })
        })
        .optional()?)
}

pub(crate) fn list_memos(conn: &Connection, checkpoint_id: &str) -> Result<Vec<ParkMemo>, ParkError> {
    let mut stmt =
        conn.prepare_cached("SELECT checkpoint_id, memo_key, payload_json, recorded_at_ms FROM memos WHERE checkpoint_id = ?1 ORDER BY memo_key ASC")?;
    let rows = stmt
        .query_map([checkpoint_id], |r| Ok(ParkMemo { checkpoint_id: r.get(0)?, memo_key: r.get(1)?, payload_json: r.get(2)?, recorded_at_ms: r.get(3)? }))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub(crate) fn delete_checkpoint(tx: &Transaction<'_>, checkpoint_id: &str) -> Result<bool, ParkError> {
    tx.prepare_cached("DELETE FROM memos WHERE checkpoint_id = ?1")?.execute([checkpoint_id])?;
    Ok(tx.prepare_cached("DELETE FROM park_checkpoints WHERE checkpoint_id = ?1")?.execute([checkpoint_id])? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::CoreState;

    #[test]
    fn exhaustive_fsm_transition_matrix_enforces_legal_edges_only() {
        let all = [ParkState::Pending, ParkState::Running, ParkState::Sleeping, ParkState::Waiting, ParkState::Completing, ParkState::Terminal];
        let mut allowed = Vec::new();
        for from in all {
            for to in all {
                if can_transition(from, to) {
                    allowed.push((from, to));
                }
            }
        }
        assert_eq!(
            allowed,
            vec![
                (ParkState::Pending, ParkState::Running),
                (ParkState::Pending, ParkState::Terminal),
                (ParkState::Running, ParkState::Sleeping),
                (ParkState::Running, ParkState::Waiting),
                (ParkState::Running, ParkState::Completing),
                (ParkState::Running, ParkState::Terminal),
                (ParkState::Sleeping, ParkState::Running),
                (ParkState::Sleeping, ParkState::Terminal),
                (ParkState::Waiting, ParkState::Running),
                (ParkState::Waiting, ParkState::Terminal),
                (ParkState::Completing, ParkState::Running),
                (ParkState::Completing, ParkState::Terminal),
            ]
        );
        // Terminal is strictly absorbing.
        for to in all {
            assert!(!can_transition(ParkState::Terminal, to));
        }
    }

    #[tokio::test]
    async fn bounds_and_illegal_transitions_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let tokens = easyhub_rt::testing::tokens();
        let (state, _) = CoreState::open(tokens.sqlite_writer_thread, tokens.interactive_io, &path).unwrap();

        // Oversized checkpoint payload rejected.
        let huge = "x".repeat(MAX_PARK_PAYLOAD_BYTES + 1);
        let err = state
            .write_park(move |tx| {
                tx.create_park_checkpoint(&NewParkCheckpoint { checkpoint_id: "dag:huge".into(), kind: ParkKind::Dag, payload_json: huge, now_ms: 100 })
            })
            .await
            .unwrap_err();
        assert!(matches!(err, ParkError::PayloadTooLarge { .. }));

        // Create valid Pending checkpoint; illegal Pending -> Sleeping fails closed.
        let cp = state
            .write_park(|tx| {
                tx.create_park_checkpoint(&NewParkCheckpoint {
                    checkpoint_id: "ask:1".into(),
                    kind: ParkKind::AskUser,
                    payload_json: r#"{"q":"continue?"}"#.into(),
                    now_ms: 100,
                })
            })
            .await
            .unwrap();
        assert_eq!(cp.state, ParkState::Pending);

        let illegal = state
            .write_park(move |tx| {
                tx.transition_park_checkpoint(&ParkTransition {
                    checkpoint_id: "ask:1".into(),
                    expected_generation: cp.generation,
                    next_state: ParkState::Sleeping,
                    wake_at_ms: Some(500),
                    wait_signals: Vec::new(),
                    payload_json: None,
                    now_ms: 110,
                })
            })
            .await
            .unwrap_err();
        assert!(matches!(illegal, ParkError::InvalidTransition { from: ParkState::Pending, to: ParkState::Sleeping }));

        // Move Pending -> Running, then reject > MAX_PARK_WAIT_SIGNALS.
        let running = state
            .write_park(|tx| {
                tx.transition_park_checkpoint(&ParkTransition {
                    checkpoint_id: "ask:1".into(),
                    expected_generation: 1,
                    next_state: ParkState::Running,
                    wake_at_ms: None,
                    wait_signals: Vec::new(),
                    payload_json: None,
                    now_ms: 120,
                })
            })
            .await
            .unwrap();
        let too_many_signals: Vec<String> = (0..=MAX_PARK_WAIT_SIGNALS).map(|i| format!("sig_{i}")).collect();
        let sig_err = state
            .write_park(move |tx| {
                tx.transition_park_checkpoint(&ParkTransition {
                    checkpoint_id: "ask:1".into(),
                    expected_generation: running.generation,
                    next_state: ParkState::Waiting,
                    wake_at_ms: None,
                    wait_signals: too_many_signals,
                    payload_json: None,
                    now_ms: 130,
                })
            })
            .await
            .unwrap_err();
        assert!(matches!(sig_err, ParkError::TooManyWaitSignals { .. }));

        // Oversized memo payload rejected.
        let huge_memo = "m".repeat(MAX_MEMO_PAYLOAD_BYTES + 1);
        let memo_err = state.write_park(move |tx| tx.put_park_memo_idempotent("ask:1", "step:1", &huge_memo, 140)).await.unwrap_err();
        assert!(matches!(memo_err, ParkError::PayloadTooLarge { .. }));

        // Malformed JSON payloads rejected fail-closed.
        let bad_cp_json = state
            .write_park(|tx| {
                tx.create_park_checkpoint(&NewParkCheckpoint {
                    checkpoint_id: "ask:badjson".into(),
                    kind: ParkKind::AskUser,
                    payload_json: "{not valid json".into(),
                    now_ms: 145,
                })
            })
            .await
            .unwrap_err();
        assert!(matches!(bad_cp_json, ParkError::InvalidPayload(_)));
        let bad_memo_json = state.write_park(|tx| tx.put_park_memo_idempotent("ask:1", "step:bad", "not-json", 146)).await.unwrap_err();
        assert!(matches!(bad_memo_json, ParkError::InvalidPayload(_)));

        // Orphan memo for nonexistent checkpoint rejected fail-closed.
        let orphan_err = state.write_park(|tx| tx.put_park_memo_idempotent("missing:cp", "step:1", "{}", 147)).await.unwrap_err();
        assert!(matches!(orphan_err, ParkError::NotFound(_)));

        // Control characters in signal rejected fail-closed.
        let ctrl_sig = state.write_park(|tx| tx.deliver_park_signal("ask:1", "bad\nsig", None, 148)).await.unwrap_err();
        assert!(matches!(ctrl_sig, ParkError::InvalidSignal(_)));

        state.close();
    }

    #[tokio::test]
    async fn daemon_restart_recovers_dag_ask_user_and_handoff_checkpoints_with_idempotent_memos() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");

        // --- Boot #1: create DAG, ask_user, and handoff_user checkpoints, record memos, park, then stop ---
        {
            let tokens = easyhub_rt::testing::tokens();
            let (state, _) = CoreState::open(tokens.sqlite_writer_thread, tokens.interactive_io, &path).unwrap();

            state
                .write_park(|tx| {
                    // 1. Long-running DAG parked in Sleeping after completing Wave 0 memos.
                    let dag = tx.create_park_checkpoint(&NewParkCheckpoint {
                        checkpoint_id: "dag:release".into(),
                        kind: ParkKind::Dag,
                        payload_json: r#"{"waves":[["build","lint"],["deploy"]],"completed":["build","lint"]}"#.into(),
                        now_ms: 1_000,
                    })?;
                    let dag = tx.transition_park_checkpoint(&ParkTransition {
                        checkpoint_id: dag.checkpoint_id,
                        expected_generation: dag.generation,
                        next_state: ParkState::Running,
                        wake_at_ms: None,
                        wait_signals: Vec::new(),
                        payload_json: None,
                        now_ms: 1_100,
                    })?;
                    assert_eq!(tx.put_park_memo_idempotent("dag:release", "dag:build", r#"{"ok":true,"sha":"abc"}"#, 1_200)?, MemoPutOutcome::Recorded);
                    assert_eq!(tx.put_park_memo_idempotent("dag:release", "dag:lint", r#"{"ok":true}"#, 1_250)?, MemoPutOutcome::Recorded);
                    tx.transition_park_checkpoint(&ParkTransition {
                        checkpoint_id: dag.checkpoint_id,
                        expected_generation: dag.generation,
                        next_state: ParkState::Sleeping,
                        wake_at_ms: Some(5_000),
                        wait_signals: Vec::new(),
                        payload_json: None,
                        now_ms: 1_300,
                    })?;

                    // 2. Long ask_user wait parked in Waiting on "user_reply".
                    let ask = tx.create_park_checkpoint(&NewParkCheckpoint {
                        checkpoint_id: "ask:prod_approval".into(),
                        kind: ParkKind::AskUser,
                        payload_json: r#"{"prompt":"Deploy v0.1.0?"}"#.into(),
                        now_ms: 1_400,
                    })?;
                    let ask = tx.transition_park_checkpoint(&ParkTransition {
                        checkpoint_id: ask.checkpoint_id,
                        expected_generation: ask.generation,
                        next_state: ParkState::Running,
                        wake_at_ms: None,
                        wait_signals: Vec::new(),
                        payload_json: None,
                        now_ms: 1_410,
                    })?;
                    tx.transition_park_checkpoint(&ParkTransition {
                        checkpoint_id: ask.checkpoint_id,
                        expected_generation: ask.generation,
                        next_state: ParkState::Waiting,
                        wake_at_ms: None,
                        wait_signals: vec!["user_reply".into()],
                        payload_json: None,
                        now_ms: 1_420,
                    })?;

                    // 3. handoff_user interrupted while Completing.
                    let handoff = tx.create_park_checkpoint(&NewParkCheckpoint {
                        checkpoint_id: "handoff:manual_fix".into(),
                        kind: ParkKind::HandoffUser,
                        payload_json: r#"{"summary":"done"}"#.into(),
                        now_ms: 1_500,
                    })?;
                    let handoff = tx.transition_park_checkpoint(&ParkTransition {
                        checkpoint_id: handoff.checkpoint_id,
                        expected_generation: handoff.generation,
                        next_state: ParkState::Running,
                        wake_at_ms: None,
                        wait_signals: Vec::new(),
                        payload_json: None,
                        now_ms: 1_510,
                    })?;
                    tx.transition_park_checkpoint(&ParkTransition {
                        checkpoint_id: handoff.checkpoint_id,
                        expected_generation: handoff.generation,
                        next_state: ParkState::Completing,
                        wake_at_ms: None,
                        wait_signals: Vec::new(),
                        payload_json: None,
                        now_ms: 1_520,
                    })?;
                    Ok(())
                })
                .await
                .unwrap();

            state.close();
        }

        // --- Boot #2 (simulated daemon restart on same SQLite file) ---
        let tokens = easyhub_rt::testing::tokens();
        let (restarted, _) = CoreState::open(tokens.sqlite_writer_thread, tokens.interactive_io, &path).unwrap();

        let recovered = restarted.recoverable_park_checkpoints().await.unwrap();
        let summary: Vec<(&str, ParkKind, ParkState, RecoveryAction)> =
            recovered.iter().map(|(cp, action)| (cp.checkpoint_id.as_str(), cp.kind, cp.state, *action)).collect();
        assert_eq!(
            summary,
            vec![
                ("dag:release", ParkKind::Dag, ParkState::Sleeping, RecoveryAction::ReArmSleep),
                ("ask:prod_approval", ParkKind::AskUser, ParkState::Waiting, RecoveryAction::AwaitSignal),
                ("handoff:manual_fix", ParkKind::HandoffUser, ParkState::Completing, RecoveryAction::ResumeInterrupted),
            ]
        );

        // Idempotent memo check after restart: re-recording `dag:build` returns original payload untouched.
        let dup = restarted.write_park(|tx| tx.put_park_memo_idempotent("dag:release", "dag:build", r#"{"ok":false,"sha":"overwrite"}"#, 4_000)).await.unwrap();
        match dup {
            MemoPutOutcome::AlreadyRecorded(memo) => {
                assert_eq!(memo.payload_json, r#"{"ok":true,"sha":"abc"}"#);
                assert_eq!(memo.recorded_at_ms, 1_200);
            }
            MemoPutOutcome::Recorded => panic!("duplicate memo must not overwrite prior memo"),
        }

        // Unawaited signal on Waiting checkpoint is refused Fail-Closed.
        let wrong_sig = restarted.write_park(|tx| tx.deliver_park_signal("ask:prod_approval", "wrong_signal", None, 4_100)).await.unwrap_err();
        assert!(matches!(wrong_sig, ParkError::SignalNotAwaited { .. }));

        // Deliver expected `user_reply` signal -> wakes ask_user Waiting -> Running -> Completing -> Terminal.
        restarted
            .write_park(|tx| {
                let woken = tx.deliver_park_signal("ask:prod_approval", "user_reply", Some(r#"{"approved":true}"#.into()), 4_200)?;
                assert_eq!(woken.state, ParkState::Running);
                let completing = tx.transition_park_checkpoint(&ParkTransition {
                    checkpoint_id: woken.checkpoint_id,
                    expected_generation: woken.generation,
                    next_state: ParkState::Completing,
                    wake_at_ms: None,
                    wait_signals: Vec::new(),
                    payload_json: None,
                    now_ms: 4_210,
                })?;
                tx.transition_park_checkpoint(&ParkTransition {
                    checkpoint_id: completing.checkpoint_id,
                    expected_generation: completing.generation,
                    next_state: ParkState::Terminal,
                    wake_at_ms: None,
                    wait_signals: Vec::new(),
                    payload_json: None,
                    now_ms: 4_220,
                })?;
                Ok(())
            })
            .await
            .unwrap();

        // Before wake deadline (4_999 ms), sleeping DAG stays asleep; at 5_000 ms it wakes -> Running -> Terminal.
        let early = restarted.write_park(|tx| tx.wake_due_sleeping_checkpoints(4_999, 10)).await.unwrap();
        assert!(early.is_empty());
        let woken = restarted.write_park(|tx| tx.wake_due_sleeping_checkpoints(5_000, 10)).await.unwrap();
        assert_eq!(woken.len(), 1);
        assert_eq!(woken[0].checkpoint_id, "dag:release");
        assert_eq!(woken[0].state, ParkState::Running);

        let dag_gen = woken[0].generation;
        let handoff_gen = restarted.park_checkpoint("handoff:manual_fix").await.unwrap().unwrap().generation;
        restarted
            .write_park(move |tx| {
                assert_eq!(tx.put_park_memo_idempotent("dag:release", "dag:deploy", r#"{"ok":true}"#, 5_100)?, MemoPutOutcome::Recorded);
                tx.transition_park_checkpoint(&ParkTransition {
                    checkpoint_id: "dag:release".into(),
                    expected_generation: dag_gen,
                    next_state: ParkState::Terminal,
                    wake_at_ms: None,
                    wait_signals: Vec::new(),
                    payload_json: None,
                    now_ms: 5_200,
                })?;
                tx.transition_park_checkpoint(&ParkTransition {
                    checkpoint_id: "handoff:manual_fix".into(),
                    expected_generation: handoff_gen,
                    next_state: ParkState::Terminal,
                    wake_at_ms: None,
                    wait_signals: Vec::new(),
                    payload_json: None,
                    now_ms: 5_210,
                })?;
                Ok(())
            })
            .await
            .unwrap();

        assert!(restarted.recoverable_park_checkpoints().await.unwrap().is_empty(), "all checkpoints reached Terminal");
        assert_eq!(restarted.park_memos("dag:release").await.unwrap().len(), 3);
        let terminal_memo = restarted.write_park(|tx| tx.put_park_memo_idempotent("dag:release", "dag:late", "{}", 5_300)).await.unwrap_err();
        assert!(matches!(terminal_memo, ParkError::InvalidTransition { from: ParkState::Terminal, to: ParkState::Terminal }));
        restarted.close();
    }

    #[test]
    fn wake_due_sleeping_and_deliver_signal_avoid_per_row_rereads() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        unsafe extern "C" fn trace_stmt(
            _mask: std::ffi::c_uint,
            ctx: *mut std::ffi::c_void,
            _p: *mut std::ffi::c_void,
            _x: *mut std::ffi::c_void,
        ) -> std::ffi::c_int {
            // SAFETY: ctx points to an AtomicUsize on the stack that outlives the trace registration.
            unsafe { &*ctx.cast::<AtomicUsize>() }.fetch_add(1, Ordering::Relaxed);
            0
        }

        fn count_stmts(conn: &Connection, f: impl FnOnce()) -> usize {
            let count = AtomicUsize::new(0);
            // SAFETY: conn is exclusively used on this thread and the trace callback is cleared right after `f`.
            unsafe {
                rusqlite::ffi::sqlite3_trace_v2(
                    conn.handle(),
                    rusqlite::ffi::SQLITE_TRACE_STMT as std::ffi::c_uint,
                    Some(trace_stmt),
                    std::ptr::from_ref(&count).cast_mut().cast(),
                );
            }
            f();
            // SAFETY: deregistering the trace callback.
            unsafe {
                rusqlite::ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
            }
            count.load(Ordering::Relaxed)
        }

        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::schema::sql::STATE_DDL).unwrap();
        {
            let tx = conn.transaction().unwrap();
            // 8 due sleeping checkpoints (out-of-order wake deadlines) + 2 future sleeping + 1 waiting.
            for i in 0..10_i64 {
                let id = format!("sleep:{i:02}");
                let cp = create_checkpoint(
                    &tx,
                    &NewParkCheckpoint { checkpoint_id: id.clone(), kind: ParkKind::Dag, payload_json: format!(r#"{{"i":{i}}}"#), now_ms: 100 },
                )
                .unwrap();
                let running = transition_checkpoint(
                    &tx,
                    &ParkTransition {
                        checkpoint_id: id.clone(),
                        expected_generation: cp.generation,
                        next_state: ParkState::Running,
                        wake_at_ms: None,
                        wait_signals: Vec::new(),
                        payload_json: None,
                        now_ms: 110,
                    },
                )
                .unwrap();
                let wake_at = if i < 8 { 1_000 + (7 - i) * 10 } else { 9_000 + i };
                transition_checkpoint(
                    &tx,
                    &ParkTransition {
                        checkpoint_id: id,
                        expected_generation: running.generation,
                        next_state: ParkState::Sleeping,
                        wake_at_ms: Some(wake_at),
                        wait_signals: Vec::new(),
                        payload_json: None,
                        now_ms: 120,
                    },
                )
                .unwrap();
            }
            let wait_cp = create_checkpoint(
                &tx,
                &NewParkCheckpoint { checkpoint_id: "wait:01".into(), kind: ParkKind::AskUser, payload_json: r#"{"q":1}"#.into(), now_ms: 100 },
            )
            .unwrap();
            let wait_run = transition_checkpoint(
                &tx,
                &ParkTransition {
                    checkpoint_id: "wait:01".into(),
                    expected_generation: wait_cp.generation,
                    next_state: ParkState::Running,
                    wake_at_ms: None,
                    wait_signals: Vec::new(),
                    payload_json: None,
                    now_ms: 110,
                },
            )
            .unwrap();
            transition_checkpoint(
                &tx,
                &ParkTransition {
                    checkpoint_id: "wait:01".into(),
                    expected_generation: wait_run.generation,
                    next_state: ParkState::Waiting,
                    wake_at_ms: None,
                    wait_signals: vec!["reply".into()],
                    payload_json: None,
                    now_ms: 120,
                },
            )
            .unwrap();
            tx.commit().unwrap();
        }

        // Waking 6 due sleeping checkpoints executes 1 SELECT + 6 UPDATE = 7 statements (no N+1 get_checkpoint re-reads).
        let tx = conn.transaction().unwrap();
        let mut woken = Vec::new();
        let wake_stmts = count_stmts(&tx, || {
            woken = wake_due_sleeping(&tx, 2_000, 6).unwrap();
        });
        assert_eq!(woken.len(), 6);
        assert_eq!(wake_stmts, 7, "expected 1 SELECT + 6 UPDATE, got {wake_stmts}");
        let expected_ids: Vec<String> = (2..8).rev().map(|i| format!("sleep:{i:02}")).collect();
        assert_eq!(woken.iter().map(|c| c.checkpoint_id.clone()).collect::<Vec<_>>(), expected_ids);
        assert!(woken.iter().all(|c| c.state == ParkState::Running && c.generation == 4 && c.wake_at_ms.is_none()));
        assert_eq!(woken[0].payload_json, r#"{"i":7}"#);

        // `deliver_signal` executes 1 SELECT + 1 UPDATE = 2 statements (no redundant get_checkpoint re-read).
        let mut signaled = None;
        let signal_stmts = count_stmts(&tx, || {
            signaled = Some(deliver_signal(&tx, "wait:01", "reply", Some(r#"{"ok":true}"#.into()), 2_100).unwrap());
        });
        assert_eq!(signal_stmts, 2, "expected 1 SELECT + 1 UPDATE, got {signal_stmts}");
        let signaled = signaled.unwrap();
        assert_eq!(signaled.state, ParkState::Running);
        assert_eq!(signaled.generation, 4);
        assert_eq!(signaled.payload_json, r#"{"ok":true}"#);
        tx.commit().unwrap();
    }
}
