//! Shared process table, slot admission/pruning, and manager `Inner` state.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::OnceLock;
use std::sync::Weak;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use easyhub_core_api::domain::process::KillReason;
use easyhub_core_api::domain::process::ProcessError;
use easyhub_protocol::ProcessHandle;
use easyhub_rt::SpawnIo;
use tokio::sync::Notify;
use tokio::sync::watch;

use super::proc::Deadlines;
use super::proc::Proc;
use super::types::ProcessConfig;
use crate::contain::Containment;

pub(super) enum Slot {
    Reserved,
    Live(Arc<Proc>),
}

pub(super) struct OwnedProc {
    // Only the current committed generation may be reached by public handle.
    pub(super) handle: Option<ProcessHandle>,
    pub(super) proc: Weak<Proc>,
    pub(super) containment: Arc<Containment>,
    pub(super) done: watch::Receiver<Option<bool>>,
}

#[derive(Default)]
pub(super) struct Table {
    pub(super) slots: HashMap<ProcessHandle, Slot>,
    pub(super) stopping: bool,
    pub(super) pending: usize,
    // Once a root ran without closed containment, it may have left an
    // unseen descendant. Keep that uncertainty without retaining idle roots.
    pub(super) incomplete_coverage: bool,
    // Ownership outlives replay, including when the handle is reused.
    pub(super) owned: Vec<OwnedProc>,
}

pub(super) struct Inner {
    pub(super) config: ProcessConfig,
    pub(super) spawn_io: SpawnIo,
    pub(super) table: Mutex<Table>,
    pub(super) admissions_settled: Notify,
    pub(super) automatic_stop: Arc<Mutex<bool>>,
    pub(super) shutdown: tokio::sync::Mutex<()>,
    pub(super) live: AtomicU32,
    pub(super) exit_counter: AtomicU64,
    pub(super) deadlines: OnceLock<Arc<Deadlines>>,
    #[cfg(test)]
    pub(super) force_surviving_descendant: std::sync::atomic::AtomicBool,
}

impl Inner {
    pub(super) fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn lookup(&self, handle: &ProcessHandle) -> Result<Arc<Proc>, ProcessError> {
        match self.table().slots.get(handle) {
            Some(Slot::Live(proc)) => Ok(Arc::clone(proc)),
            _ => Err(ProcessError::UnknownHandle),
        }
    }

    pub(super) fn survivor_containment(&self, handle: &ProcessHandle) -> Option<(Arc<Containment>, bool)> {
        let table = self.table();
        match table.slots.get(handle) {
            Some(Slot::Live(proc)) => {
                let proc = Arc::clone(proc);
                drop(table);
                Some((Arc::clone(&proc.containment), proc.root_ended()))
            }
            Some(Slot::Reserved) => None,
            None => table.owned.iter().find(|owned| owned.handle.as_ref() == Some(handle)).map(|owned| (Arc::clone(&owned.containment), true)),
        }
    }

    /// Reserves the handle and one of the live-process slots.
    pub(super) fn admit(self: &Arc<Self>, handle: &ProcessHandle) -> Result<Admission, ProcessError> {
        let mut table = self.table();
        if table.stopping {
            return Err(ProcessError::Revoked);
        }
        match table.slots.get(handle) {
            Some(Slot::Reserved) => return Err(ProcessError::HandleInUse),
            Some(Slot::Live(proc)) if proc.exit.get().is_none() => {
                return Err(ProcessError::HandleInUse);
            }
            _ => {}
        }
        let limit = self.config.max_processes;
        if limit > 0 {
            self.live.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < limit).then_some(n + 1)).map_err(|_| ProcessError::LimitReached { limit })?;
        } else {
            self.live.fetch_add(1, Ordering::AcqRel);
        }
        self.prune_exited(&mut table.slots);
        table.owned.retain(|owned| *owned.done.borrow() != Some(true) || !owned.containment.shutdown_idle());
        for owned in &mut table.owned {
            if owned.handle.as_ref() == Some(handle) {
                owned.handle = None;
                // End the previous Windows job on handle reuse while keeping the handle to confirm its exit,
                // unless the prior command finished naturally and preserved its background servers.
                #[cfg(windows)]
                if !owned.containment.preserved_on_exit() {
                    owned.containment.kill();
                }
            }
        }
        table.slots.insert(handle.clone(), Slot::Reserved);
        table.pending += 1;
        Ok(Admission { inner: Arc::clone(self), handle: handle.clone(), committed: false })
    }

    pub(super) fn containment_idle(&self, proc: &Proc) -> bool {
        let idle = proc.containment.shutdown_idle();
        #[cfg(test)]
        let idle = idle && !self.force_surviving_descendant.load(Ordering::Acquire);
        idle
    }

    pub(super) fn finished(&self, proc: &Arc<Proc>, reaped: bool) {
        let idle = reaped && self.containment_idle(proc);
        let mut table = self.table();
        proc.done.send_replace(Some(reaped));
        if idle {
            table.owned.retain(|owned| !Arc::ptr_eq(&owned.containment, &proc.containment));
        }
        self.prune_exited(&mut table.slots);
    }

    /// Bounds full replay records without making containment depend on process
    /// listings (which may see zombies or fail to identify live group members).
    fn prune_exited(&self, table: &mut HashMap<ProcessHandle, Slot>) {
        let mut exited: Vec<(u64, ProcessHandle)> = table
            .iter()
            .filter_map(|(handle, slot)| match slot {
                Slot::Live(proc) if proc.exit.get().is_some() => Some((proc.exit_order.load(Ordering::Acquire), handle.clone())),
                _ => None,
            })
            .collect();
        if exited.len() <= self.config.retained_exits {
            return;
        }
        exited.sort();
        let extra = exited.len() - self.config.retained_exits;
        for (_, handle) in exited.into_iter().take(extra) {
            table.remove(&handle);
        }
    }

    pub(super) fn deadlines(&self) -> &Arc<Deadlines> {
        self.deadlines.get_or_init(Deadlines::start)
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let table = self.table.get_mut().unwrap_or_else(|e| e.into_inner());
        if !table.stopping {
            for slot in table.slots.values() {
                if let Slot::Live(proc) = slot {
                    let _ = proc.kill(KillReason::OwnerClosed);
                }
            }
        }
        if let Some(deadlines) = self.deadlines.get() {
            deadlines.close();
        }
    }
}

/// A reserved handle and live-process slot, released unless the spawn commits.
pub(super) struct Admission {
    inner: Arc<Inner>,
    handle: ProcessHandle,
    committed: bool,
}

impl Admission {
    pub(super) fn commit(&mut self, proc: &Arc<Proc>) {
        self.committed = true;
        let mut table = self.inner.table();
        if let Some(owned) = table.owned.iter_mut().find(|owned| Arc::ptr_eq(&owned.containment, &proc.containment)) {
            owned.handle = Some(self.handle.clone());
        }
        table.slots.insert(self.handle.clone(), Slot::Live(Arc::clone(proc)));
        // A short-lived child can finish before its admission commits.
        if proc.exit.get().is_some() {
            self.inner.prune_exited(&mut table.slots);
        }
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut table = self.inner.table();
        if !self.committed {
            if matches!(table.slots.get(&self.handle), Some(Slot::Reserved)) {
                table.slots.remove(&self.handle);
            }
            self.inner.live.fetch_sub(1, Ordering::AcqRel);
        }
        table.pending -= 1;
        if table.stopping && table.pending == 0 {
            self.inner.admissions_settled.notify_waiters();
        }
    }
}
