use std::sync::Arc;

use easyhub_rt::LaneToken;

use crate::compose::stop_part;
use crate::compose_legacy::{
    LEGACY_ROUTINES_DB_WAIT, carry_over_legacy_deliveries, carry_over_legacy_routines, legacy_deliveries_marker, legacy_routines_marker, old_cluster_present,
};

use super::built::Real;
use super::stop::{StopStep, workers_step};

/// How long the code graph helper may take to drain before it is killed, when it retires idle and at the stop: the budget the
/// stop steps run under.
pub(super) fn code_graph_drain_limit() -> std::time::Duration {
    crate::lifecycle::ReleaseBudgets::default().close_data_handles
}

impl Real {
    /// The first stop step: closing is requested (the warm-up timers and the other `isCloseRequested` readers stop at once), then every
    /// loaded thread stops (`SessionDirectory::shutdown`, Node `teardown.mjs:192`).
    pub fn session_shutdown_step(&self, reason: Arc<crate::compose::StopReasonCell>) -> impl std::future::Future<Output = ()> + Send + 'static {
        let (closing, worktrees, maintenance, directory) =
            (self.close_requested.clone(), self.worktree_stop.clone(), self.maintenance_stop.clone(), self.directory.clone());
        let (dispatch, host) = (self.agent_dispatch.clone(), self.agent_host.clone());
        let code_graph = self.code_graph_host.clone();
        let exec = self.exec.clone();
        let schedule_end = self.maintenance_loop.lock().unwrap_or_else(|e| e.into_inner()).take();
        let mark_rewrites_end = self.mark_rewrites.stop();
        async move {
            closing.cancel();
            worktrees.cancel(); // the maintenance stops before the directory it reads is shut down
            maintenance.cancel();
            // The owed rewrites end after the session in hand, before the index and the logs they write are closed.
            stop_part("the owed mark rewrites", mark_rewrites_end).await;
            // The schedule ends before the directory shuts down: a running cleanup tick reads the directory.
            if let Some(schedule_end) = schedule_end {
                let _ = stop_part("the maintenance schedule", schedule_end).await;
            }
            // The hidden-role runs end while the sessions they run on still exist, then their provider connections close.
            // Node aborts each run with the daemon's stop reason: `agent-dispatch.mjs:60` `abortAll(reason)` is `controller.abort(new Error(reason))`, and `reason` is
            // `daemon.mjs:272` `shutdown(reason)` (via `:316` `sessionRuntimeHost.close(reason)`). The release states it before its first step (run-host-42:
            // `CorePort::release_started` -> `ComposedCore::set_stop_reason`): a signal's name, or `ReleaseCause::node_text()`.
            let reason = reason.get().expect("the release states the stop reason before its first step (ComposedCore::set_stop_reason)");
            dispatch.abort_all(reason);
            host.close();
            // `shutdown_for(reason)` (flip-agent-worlds-11): only a process-exit reason closes every session's agents first (`teardown.mjs:226-237`).
            stop_part("the directory's shutdown", directory.shutdown_for(reason)).await;
            if stop_part("the code graph helper's close", code_graph.close(code_graph_drain_limit())).await == easyhub_graph_host::CloseOutcome::Killed {
                tracing::warn!("[code_graph] the helper did not drain at stop and was killed");
            }
            // Node's `process.once('exit', drainShellSnapshots)` (shell-snapshot.mjs): the sessions' shells are gone, so the snapshots they sourced go too.
            stop_part("the shell snapshots' drain", exec.drain_snapshots(&tokio_util::sync::CancellationToken::new())).await;
        }
    }
}

impl Real {
    /// After ready: a data directory that already holds a PostgreSQL cluster starts it off the request path (Node's `startPostgresInBackground`).
    pub fn open_memory_in_background(&self) {
        if self.skip_memory {
            self.log.log("memory runtime skipped (EASYHUB_DAEMON_SKIP_MEMORY=1)");
            return;
        }
        self.memory.open_in_background();
        self.carry_over_legacy_routines_in_background();
    }

    /// The upgrade's `legacyRoutines` step (`easyhub_migrate::post_upgrade`): the schedules and webhook endpoints 1.4.5 kept in its
    /// database come into the core state, and the scheduler arms them in this run. Off the boot path, after the memory database is
    /// ready (it is read from there). A done step costs one marker read; a step that failed is logged and runs again at the next start.
    fn carry_over_legacy_routines_in_background(&self) {
        let (state, memory, channels, admin, log, lane, closing) = (
            self.core_state.clone(),
            self.memory.clone(),
            self.channels.clone(),
            self.channel_admin.clone(),
            self.log.clone(),
            self.maintenance_io,
            self.close_requested.clone(),
        );
        easyhub_rt::spawn("legacy-routines-step", easyhub_rt::TaskClass::Work, async move {
            let marker = legacy_routines_marker();
            let deliveries_marker = legacy_deliveries_marker();
            let source = easyhub_services::scheduler::legacy::PgLegacyRoutines::new(memory.memory_access());
            let (for_cluster, for_ready, for_arm) = (memory.clone(), memory.clone(), (channels, admin));
            let (deliveries_cluster, deliveries_ready) = (memory.clone(), memory.clone());
            let routines = carry_over_legacy_routines(
                &state,
                &marker,
                move || Box::pin(old_cluster_present(lane, for_cluster.data_dir().join("pgdata").join("PG_VERSION"))),
                move || Box::pin(async move { for_ready.memory_access().ready_within(LEGACY_ROUTINES_DB_WAIT).await.map_err(|error| error.message()) }),
                &source,
                move || {
                    Box::pin(async move {
                        let (channels, admin) = for_arm;
                        channels.reload_runtime().await?;
                        admin.schedule_automation_autostart();
                        Ok(())
                    })
                },
            );
            // The dedup log follows the routines: it is written only for endpoints the store holds. It is a step of its own so an
            // installation whose routines step is already recorded still gets it.
            let step = async {
                let done = routines.await?;
                for row in &done.skipped {
                    log.log(&format!("legacy routines: left out, it could not be read: {row}"));
                }
                if done.ran {
                    log.log(&format!(
                        "legacy routines: carried over {} schedules and {} webhook endpoints from the 1.4.5 database ({} kept as the new store had them, {} could not be read)",
                        done.schedules,
                        done.endpoints,
                        done.kept,
                        done.skipped.len()
                    ));
                }
                let delivered = carry_over_legacy_deliveries(
                    &state,
                    &deliveries_marker,
                    move || Box::pin(old_cluster_present(lane, deliveries_cluster.data_dir().join("pgdata").join("PG_VERSION"))),
                    move || {
                        Box::pin(async move { deliveries_ready.memory_access().ready_within(LEGACY_ROUTINES_DB_WAIT).await.map_err(|error| error.message()) })
                    },
                    &source,
                )
                .await?;
                for row in &delivered.skipped {
                    log.log(&format!("legacy deliveries: left out, it could not be read: {row}"));
                }
                if delivered.ran {
                    log.log(&format!(
                        "legacy deliveries: carried over {} webhook delivery claims from the 1.4.5 database ({} could not be read)",
                        delivered.deliveries,
                        delivered.skipped.len()
                    ));
                }
                Ok::<(), String>(())
            };
            tokio::select! {
                () = closing.cancelled() => {}
                outcome = step => if let Err(error) = outcome {
                    log.log(&format!("legacy routines: the upgrade step did not complete, the next start runs it again: {error}"));
                },
            }
        });
    }

    /// After ready (daemon.mjs:1284-1293): the session a manual Remote ON pinned before the last stop is bound again, off the boot path.
    pub fn restore_remote_intent(&self) {
        let (calls, log) = (self.channel_calls.clone(), self.log.clone());
        if calls.pinned_session().is_none() {
            return;
        }
        easyhub_rt::spawn("remote-intent-restore", easyhub_rt::TaskClass::Work, async move {
            if !calls.restore_intent().await {
                log.log("remote intent restore declined (session unavailable)");
            }
        });
    }

    /// When detached terminal workers are opted in (`EASYHUB_DETACHED_TERMINAL_WORKER`), reattaches any
    /// surviving non-sandboxed interactive terminal tabs in the background after daemon boot.
    pub fn recover_detached_terminals_in_background(&self) {
        if !self.terminal.tabs().has_detached_worker() {
            return;
        }
        let terminal = self.terminal.clone();
        easyhub_rt::spawn("detached-terminal-recovery", easyhub_rt::TaskClass::Work, async move {
            let _ = terminal.recover_detached().await;
        });
    }

    /// Closes `state/core.sqlite` and `index/store.sqlite` after the stop steps, so a core composed on a folder the process
    /// removes while it lives on (the exec's private root) leaves no file open in it. Blocks until both writers are done.
    pub fn close_data_files(&self) {
        self.catalog_index.close();
        self.core_state.close();
    }

    /// Mixy's heartbeat on its timers (daemon.mjs:1212, `startMixyHeartbeat`: first check after `FIRST_TICK`, then every `TICK`). Idempotent: a second call starts nothing.
    pub fn start_heartbeat(&self) {
        self.heartbeat_run.get_or_init(|| {
            easyhub_services::bots::beat::start_mixy_heartbeat(
                self.heartbeat.clone(),
                easyhub_services::bots::beat::FIRST_TICK,
                easyhub_services::bots::beat::TICK,
            )
        });
    }

    /// The sub-agent retention cycle (`_retainSubAgents` of the idle cleanup): first pass an interval after the start. Idempotent.
    pub fn start_sub_agent_retention(&self) {
        let mut running = self.sub_agent_retention.lock().unwrap_or_else(|e| e.into_inner());
        if running.is_none() {
            let host = Arc::new(
                easyhub_core_session::session::sub_agent_retention::DirectoryRetention::new(
                    self.directory.clone(),
                    self.catalog_index.clone(),
                    self.archive_stamps.clone(),
                )
                .persisted(self.core_state.clone()),
            );
            let now: Arc<dyn Fn() -> f64 + Send + Sync> = Arc::new(easyhub_core_session::session::sub_agent_retention::now_ms);
            // Settings → General → Sessions (`startSessionRetentionSchedule`, desktop-service.ts:1128): its own record over the same config; a pass every interval while this PC is idle.
            let record = Arc::new(easyhub_core_session::session::thread_settings::ConfigArchiveRetention::new(
                self.config.clone(),
                Arc::new(|| easyhub_rt::utc_now!().timestamp_millis()),
            ));
            let log: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|line| easyhub_rt::node_stderr!("{line}"));
            let auto = easyhub_core_session::session::auto_retention::DirectoryAutoRetention::new(
                self.directory.clone(),
                self.catalog_index.clone(),
                self.config.clone(),
                record,
                self.domains.clone(),
                self.archive_trees.clone(),
                log,
            );
            *running = Some(crate::session_retention::start(host, now.clone()).with_auto(auto, self.system_idle.clone(), now));
        }
    }

    /// Cancels the retention cycle and awaits it, before the directory it works through shuts down. A stop before the start ends nothing.
    pub fn sub_agent_retention_step(&self) -> StopStep {
        let running = self.sub_agent_retention.clone();
        (
            "sub-agent retention",
            Box::pin(async move {
                let taken = running.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(cycle) = taken {
                    cycle.end().await;
                }
            }),
        )
    }

    /// The idle sweep's store (session/manager/idle-cleanup.mjs): rows from the session index, closes through the directory; `stop` is its shutdown.
    pub fn sweep_store(&self, data_dir: &std::path::Path, stop: tokio_util::sync::CancellationToken) -> Arc<crate::sweep_store::DirectorySweepStore> {
        let rows = Arc::new(crate::sweep_store::CatalogSweepRows::new(self.catalog_index.clone(), data_dir.join("sessions")));
        let scratch = crate::sweep_store::ScratchReaper::new(data_dir, self.maintenance_io);
        Arc::new(crate::sweep_store::DirectorySweepStore::new(rows, self.directory.clone(), stop).with_scratch(scratch))
    }

    /// The very first stop step (daemon.mjs:285, `stopHeartbeat?.()`): the timers are cleared at once and no check begins after it.
    pub fn heartbeat_halt_step(&self) -> StopStep {
        let run = self.heartbeat_run.clone();
        (
            "heartbeat timers",
            Box::pin(async move {
                if let Some(running) = run.get() {
                    running.halt();
                }
            }),
        )
    }

    /// wait heartbeatEnded (daemon.mjs:312): the check that was running ends after the model proxy closed, before the session service stops. `flushHeartbeatState` needs no step: `HeartbeatStore::update` awaits its write in its caller.
    pub fn heartbeat_ended_step(&self) -> StopStep {
        let run = self.heartbeat_run.clone();
        (
            "heartbeat check",
            Box::pin(async move {
                if let Some(running) = run.get() {
                    running.ended().await;
                }
            }),
        )
    }

    /// The first stop step (`daemon.mjs:302`): `modelProxyBridge.close`, before the session service stops, so the relayed calls settle while what they depend on exists.
    /// Node ends the heartbeat's timers just before it (heartbeat_halt_step).
    pub fn close_step(&self) -> StopStep {
        let proxy = self.model_proxy.clone();
        ("model proxy", Box::pin(async move { proxy.close().await }))
    }

    /// The stop steps after the directory's, in the order of Node's `shutdown(reason)` (`daemon.mjs:272`); each failure is logged as Node logs it and the next step runs.
    /// - the durable-write drain (`:339`, `drainProcessWrites`): the usage ledger's queued rows land, then its writers are released (`closeUsageLedgers`);
    /// - `gatewaySessionRoutesSettled` (`:345`), the statusline route changes queued by the closed sessions;
    /// - the ACP agents' shared servers, each closed as the end of its input closes it, so none leaves what it unpacked in its
    ///   temporary folder (before the process manager ends what is left by force);
    /// - `releaseAllComputerSessions` (`:356`);
    /// - the room host: Node's desktop service unregisters its room host when it ends (`desktop-service.ts:792`); here the core's registration ends, so a relay refuses with Node's text;
    /// - the terminals: Node's desktop host disposes its terminal manager when it ends (`desktop-operations.ts:681` `terminals.disposeAll`); here the core owns the tabs;
    /// - `channels.stop` (`:370`), which stops the scheduler and the channel services;
    /// - `memoryRuntime.stop` (`:377`), whose PostgreSQL stop follows its last user (`pgStop.finish()`, `:383`);
    /// - the voice installer's held locks, the last step of the stop.
    ///
    /// The hook bus has no stop in Node or here: it owns no task, timer or connection between calls. The MCP servers are not closed by Node's shutdown either
    /// (`disconnectAll` has no caller on that path); they end with the process.
    pub fn runtime_stop_steps(&self, reason: Arc<crate::compose::StopReasonCell>) -> Vec<StopStep> {
        let agent_index = workers_step(self.workers.clone(), self.log.clone());
        let (ledgers, log) = (self.ledgers.clone(), self.log.clone());
        let drain: StopStep = (
            "usage ledger",
            Box::pin(async move {
                if let Some(open) = ledgers.if_open()
                    && let Err(error) = open.writer.settle_writes().await
                {
                    log.log(&format!("durable write drain failed: {error}"));
                }
                ledgers.close_all();
            }),
        );
        let routes = self.gateway_routes.clone();
        let gateway: StopStep = ("gateway routes", Box::pin(async move { routes.settled().await }));
        let agents = self.acp_agents.clone();
        let acp: StopStep = ("acp-agents", Box::pin(async move { agents.shutdown().await }));
        let computer = self.computer.clone();
        let computers: StopStep = (
            "computer sessions",
            Box::pin(async move {
                if let Some(pool) = computer {
                    pool.release_all().await;
                }
            }),
        );
        let room_host = self.room_host.clone();
        let detach: StopStep = ("room host", Box::pin(async move { room_host.unregister() }));
        let terminal = self.terminal.clone();
        let terminals: StopStep = (
            "terminals",
            Box::pin(async move {
                if terminal.tabs().has_detached_worker() {
                    terminal.tabs().detach_all();
                } else {
                    terminal.tabs().dispose_all();
                }
            }),
        );
        let (channels, log) = (self.channels.clone(), self.log.clone());
        let channel_step: StopStep = (
            "channels",
            Box::pin(async move {
                let reason = reason.get().expect("the release states the stop reason before its first step (ComposedCore::set_stop_reason)");
                // A deferred automation start (save or boot) ends and is joined first, so it cannot start services after the teardown.
                channels.shutdown_scheduled_start().await;
                if let Err(error) = easyhub_services::channels::tools::ChannelLifecycle::stop_owned_runtime(&*channels, reason).await {
                    log.log(&format!("channels.stop failed: {error}"));
                }
            }),
        );
        let memory = self.memory.clone();
        let memory_step: StopStep = ("memory", Box::pin(async move { memory.stop_for_quit().await }));
        let (lane, log) = (self.maintenance_io, self.log.clone());
        let voice: StopStep = (
            "voice installer locks",
            Box::pin(async move {
                // The release removes lock files: a blocking call, so a lane job.
                let job = lane.submit(&tokio_util::sync::CancellationToken::new(), |_| easyhub_services::voice::release_held_locks());
                match job {
                    Ok(job) => {
                        if let Err(error) = job.await {
                            log.log(&format!("voice installer lock release failed: {error}"));
                        }
                    }
                    Err(_) => log.log("voice installer lock release failed: the maintenance lane is full"),
                }
            }),
        );
        // `settleGatewayUsageWrites` (the teardown's `settlePersistence`): the buffered gateway usage events land and their
        // compaction runs. The process's `exit` hook (`flushGatewayUsageEventsSync`) is not a stop step: a stuck step skips the
        // steps, so `compose::flush_at_exit` writes what was recorded since on every release path.
        let usage = self.gateway_usage.clone();
        let settle: StopStep = ("gateway usage", Box::pin(async move { usage.settle().await }));
        vec![
            self.connections.stop_step(),
            self.screens.stop_step(),
            settle,
            agent_index,
            drain,
            gateway,
            acp,
            computers,
            detach,
            terminals,
            channel_step,
            memory_step,
            voice,
        ]
    }
}
