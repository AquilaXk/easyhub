{
    // ---- 10. memory, session deps, owed parts, the turn path ----------------------------------
    // The one catalog index (`<data>/index/store.sqlite`): `StoreThreads` and `DirectoryImportSessions` hold this handle. Its open
    // (a boot purge, a rebuild from the logs when needed) blocks, so it is a maintenance lane job.
    boot.boot_mark("before-catalog-index-open");
    let index_job_began = Arc::new(std::sync::OnceLock::new());
    let open_index = async {
        let (data, thread, read, rebuild, began) =
            (b.data_dir.clone(), b.tokens.sqlite_writer_thread, b.tokens.interactive_io, b.rebuild.clone(), index_job_began.clone());
        b.tokens
            .maintenance_io
            .submit(&b.cancel, move |lane| {
                let _ = began.set(std::time::Instant::now());
                easyhub_store::sqlite::SqliteStore::open_reporting(lane, thread, read, &data, Some(&rebuild), easyhub_store::sqlite::RepairStart::WithheldSet)
            })
            .map_err(|_| ComposeError::CatalogIndex("the maintenance lane refused the job".to_owned()))? // new variant, added with the flip
            .await
            .map_err(|_| ComposeError::CatalogIndex("the open job was dropped".to_owned()))?
            .map_err(|e| ComposeError::CatalogIndex(e.to_string()))
    };
    // Loading the archive entries only reads `state/core.sqlite`; only projecting them needs the open catalog.
    // Finish both opens before handling errors so an archive read failure cannot strand a queued catalog open.
    let (catalog_index, archive_states) = tokio::join!(open_index, easyhub_store::archive_state::ArchiveStates::open(b.core_state.clone()),);
    if let Some(began) = index_job_began.get() {
        boot.boot_mark_at("catalog-index-job-started", *began);
    }
    let catalog_index = catalog_index?;
    for (step, ended) in catalog_index.boot_steps() {
        boot.boot_mark_at(&format!("catalog-index-{step}"), ended);
    }
    crate::catalog_index_section::spawn(catalog_index.clone(), state.publisher.clone(), b.cancel.child_token());
    let archive_states = archive_states.map_err(|e| ComposeError::CatalogIndex(format!("the session archive authority: {e}")))?;
    boot.boot_mark("before-archive-states-bind");
    // The projection waits behind the catalog writer (seconds at start) and the first screen reads archive state through the bound
    // snapshot, so only the binding is awaited; the entries are owed to the index until the projection (or the recent search,
    // which settles owed entries first) writes them. The projection starts once the core serves (`ComposedCore::start_archive_projection`).
    archive_states.bind_index_deferred(&catalog_index).map_err(|e| ComposeError::CatalogIndex(format!("the session archive authority: {e}")))?;
    boot.boot_mark("archive-states-bound");
    let _ = engine_catalog.set(Arc::new(catalog_index.clone())); // the browser card's requester reads the asking session's listed row
    // A 1.4.5 desktop run on this data afterwards reads the archive state from its profile's `desktop-session-metadata.json`: every
    // commit is mirrored there by the mirror's own task, after the commit answered. A failed write is owed and carried by the next
    // one (and every entry is owed again at each start); the start does not wait for it.
    if let Some(profile) = easyhub_migrate::desktop_profile::desktop_profile_dir(None)
        && let Err(error) = archive_states.bind_desktop_mirror(&profile, b.tokens.durability_io)
    {
        tracing::warn!("[easyhub-session] The 1.4.5 session metadata file did not take the archive state yet: {error}");
    }
    // The bundled PostgreSQL runtime (downloaded first when the active one is missing or damaged, `ensureRuntime`), then the memory stack.
    // Node installs the runtime inside the memory start (`supervisor.mjs:484`), which runs at the first memory use and never at daemon boot: so the install is handed to the
    // stack as what it runs when the database is first opened, not awaited here (a fresh profile downloads about 22 MB and runs `initdb`).
    // The first start downloads the database runtime and the embedding model: each is a desktop notice while it runs, so the app says so instead of looking hung (Node reported no progress here; the nothing-lost finding mem.pg-progress asks for it).
    let start_notices = MemoryStartNotices::new(desktop_notices.clone());
    let pg_runtime = {
        use easyhub_services::memory::pg::runtime_install as pg;
        let (data_dir, release_repositories, durability, maintenance, now) =
            (b.data_dir.clone(), pg::repositories_env(|name| (b.env)(name)), b.tokens.durability_io, b.tokens.maintenance_io, now_ms.clone());
        let notices = start_notices.clone();
        let production: easyhub_services::memory::boot::PgInstall = Arc::new(move |cancel| {
            let (data_dir, release_repositories, now, notices) = (data_dir.clone(), release_repositories.clone(), now.clone(), notices.clone());
            Box::pin(async move {
                let options = pg::InstallOptions {
                    data_dir,
                    manifest: pg::Manifest::bundled().map_err(|e| easyhub_services::memory::error::MemoryError::Runtime(e.to_string()))?,
                    platform: pg::Platform::current(),
                    release_repositories,
                    durability,
                    maintenance,
                    now,
                    progress: Some(notices.sink(MemoryStartNotices::DATABASE)),
                };
                let installed = pg::ensure_runtime(&options, &cancel).await;
                installed.map(|installed| installed.runtime_dir).map_err(|e| easyhub_services::memory::error::MemoryError::Runtime(e.to_string()))
            })
        });
        #[cfg(test)]
        let production = b.pg_install.clone().unwrap_or(production);
        easyhub_services::memory::boot::PgRuntimeSource::Install(production)
    };
    let store_threads = Arc::new(easyhub_core_session::session::StoreThreads::new(
        &b.data_dir,
        blobs.clone(),
        catalog_index.clone(),
        easyhub_store::log::WriterDeps {
            io: Arc::new(easyhub_store::log::OsIo),
            blobs: blobs.clone(),
            ownership: ownership.clone(),
            index: Arc::new(catalog_index.clone()),
        },
        b.tokens.maintenance_io,
    ));
    // One instance for the actors and the logs: what a log rewrites after a mark is what the actors hold in full.
    let sensitive_marks: Arc<dyn easyhub_core_session::session::SensitiveMarks> =
        Arc::new(easyhub_core_session::session::store::SensitiveMarksOf::new(sensitive.clone()));
    if store_threads.redact_with(sensitive_marks.clone()).is_err() {
        unreachable!("the thread store is bound once, here");
    }
    // Before any thread is served (no directory can open a log yet): restore journaled marks and withhold every session still
    // owing its rewrite from every read. The rewrites run behind the serving core (a start with hundreds owed spent minutes
    // here before its first screen): each session is answered again once its own is done, a read of one still owed asks for
    // it next, and the boot's progress counts them while they run. A quit ends them between two sessions; the journal keeps
    // what is done, so the next start rewrites only the rest.
    boot.boot_mark("before-sensitive-marks-settle");
    let owed_rewrites =
        store_threads.owe_marks(b.tokens.durability_io, Some(&b.rebuild)).await.map_err(|e| ComposeError::Config(format!("sensitive marks: {e:?}")))?;
    boot.boot_mark("sensitive-marks-owed");
    // Only now, with this boot's withheld set committed: waiting for every repair starts them, and one that ran before the set
    // was in would project what it withholds, or leave a session whose mark was settled just before a kill with nothing to
    // release it.
    if catalog_index.rebuilding() {
        let (index, log) = (catalog_index.clone(), b.log.clone());
        drop(easyhub_rt::spawn("catalog-index-rebuild-end", easyhub_rt::TaskClass::Work, async move {
            let ended = index.reconciled().await;
            log.boot_mark("catalog-index-rebuild-ended");
            if let Err(error) = ended {
                tracing::warn!("[index] the rebuild behind the serving core ended unfinished: {error:?}");
            }
        }));
    }
    let mark_rewrites = MarkRewritesRun::start(owed_rewrites, b.cancel.child_token());
    b.acquired.on_release("sensitive-mark-rewrites", mark_rewrites.stop());
    // The stored sessions, shared with the search backfill and `StoredConsumers`; the snapshot cleanups, built once.
    let session_lanes =
        || easyhub_core_session::session::SessionLanes { cpu: b.tokens.cpu_interactive, io: b.tokens.interactive_io, durability: b.tokens.durability_io };
    // A hook payload's `transcript_path` (`hookTranscriptPath`): the bus asks the session's export just before a handler runs; a delete removes the file (the purge's `transcript_export`).
    hook_bus
        .bind_transcripts(Arc::new(easyhub_core_session::session::transcript_export::TranscriptFiles::new(
            &b.data_dir,
            store_threads.clone(),
            session_lanes(),
            b.tokens.maintenance_io,
        )))
        .map_err(|_| ComposeError::AlreadyBound("hook transcripts"))?;
    let stored_sessions = Arc::new(easyhub_core_session::session::search_backfill::StoredSearchSessions::new(store_threads.clone(), session_lanes()));
    let late_cycle_llm = Arc::new(crate::late_session::LateCycleLlm::default()); // bound after `TurnPath::new` (the memory stack is an input of it)
    if let Some(provider) = b.models.embeddings.clone() {
        start_notices.follow_embedding_install(provider, b.acquired.token());
    }
    let memory = easyhub_services::memory::boot::MemoryStack::start(easyhub_services::memory::boot::MemoryBoot {
        data_dir: b.data_dir.clone(),
        pg_runtime,
        embedder: b.models.embeddings.clone(),
        embedding_provider: config.full().get("embedding").and_then(|e| e.get("provider")).and_then(serde_json::Value::as_str).map(str::to_owned),
        flags: easyhub_services::memory::runtime::RuntimeFlags::default(),
        progress: Some(start_notices.sink(MemoryStartNotices::EMBEDDING)),
        sensitive: sensitive.clone(),
        lane: b.tokens.durability_io,
        maintenance: b.tokens.maintenance_io,
        transcripts: Some(easyhub_services::memory::boot::TranscriptWatch {
            projects_root: easyhub_home.join("projects"),
            folders: core_watcher.clone(),
            sink: transcript_sink,
            timer: Arc::new(easyhub_services::bots::delivery::env::SleepRetry),
        }),
        cycles: Some(easyhub_services::memory::boot::CycleBoot {
            config: Arc::new(easyhub_services::memory::cycles::config::DocCycleConfig::new(
                {
                    let config = config.clone();
                    Arc::new(move || config.full())
                },
                easyhub_services::memory::cycles::config::process_env(),
            )),
            llm: late_cycle_llm.clone(),
            timer: Arc::new(easyhub_services::bots::delivery::env::SleepRetry),
        }),
        backfill: Some(easyhub_services::memory::boot::BackfillBoot {
            stored: stored_sessions.clone(),
            timer: Arc::new(easyhub_services::bots::delivery::env::SleepRetry),
        }), // the same `StoredSearchSessions` as `StoredConsumers` and `StoredWorktreeSessions`
        processes: b.tidy_processes.clone(),
        cancel: b.acquired.token(), // a stop during startup ends the `initdb` and the PostgreSQL start wait
    })
    .await
    .map_err(|e| ComposeError::MemoryRuntime(e.to_string()))?;
    // The database notice covers the whole opening, `initdb` and the postmaster included: it goes when the opening ends (done, failed or cancelled), not when the download does.
    memory.on_opening_end({
        let notices = start_notices.clone();
        Arc::new(move || notices.clear(MemoryStartNotices::DATABASE))
    });
    // Every later failure of this composition stops the stack, PostgreSQL last (`memoryRuntime.stop`, `daemon.mjs:377,383`); a composed core stops it in its own stop step.
    b.acquired.on_release("memory", {
        let memory = memory.clone();
        async move { memory.stop_for_quit().await }
    });
    // The one session-search writer of the memory service: `SessionDeps.search` and the import sessions ingest through it.
    // Under `EASYHUB_DAEMON_SKIP_MEMORY=1` the process has no memory runtime, and its session-search copy would start one.
    let skip_memory = (b.env)("EASYHUB_DAEMON_SKIP_MEMORY").as_deref() == Some("1");
    let session_search = Arc::new(easyhub_core_session::session::SessionSearchTurns::new((!skip_memory).then(|| memory.search())));
    // The search-copy debts the owed rewrites leave (and an earlier boot's) are discharged through the memory stack; without
    // a memory runtime they stay owed for a boot that has one, and no search answers those sessions meanwhile.
    if !skip_memory {
        mark_rewrites.discharge(store_threads.clone(), Arc::new(MemorySearchCopy { memory: memory.clone(), stored: stored_sessions.clone() }));
    }
    let pending = |directory: &Arc<easyhub_core_session::session::SessionDirectory>| pending_rows(directory, clock.clone());
    let _ = pending;
    // The thread store: `StoreThreads::over_data_dir` with the ONE `BlobStore` instead of a second one it would make itself:
    // the sessions directory first (a maintenance job), then the writer deps the same way `over_data_dir` builds them.
    {
        let sessions_dir = b.data_dir.join("sessions");
        b.tokens
            .maintenance_io
            .submit(&b.cancel, move |_lane| easyhub_store::fsio::create_dir_durable(&sessions_dir))
            .map_err(|_| ComposeError::StateDir(std::io::Error::other("the maintenance lane refused the sessions directory")))?
            .await
            .map_err(|e| ComposeError::StateDir(std::io::Error::other(e)))?
            .map_err(|e| ComposeError::StateDir(std::io::Error::other(format!("{e:?}"))))?;
    }
    let trusted_root_cleanup =
        crate::worktree_cache_cleanups::TrustedRootCleanup::new(project_registry.clone(), &b.data_dir, b.tokens.maintenance_io, &b.cancel)
            .await
            .map_err(|e| ComposeError::StateDir(std::io::Error::other(e)))?;
    let worktrees = Arc::new(
        easyhub_scm::worktree::manager::Worktrees::new(scm.clone(), b.data_dir.clone())
            .with_root_cleanup(Arc::new(easyhub_scm::worktree::release::FolderReleaseCleanup::new(folder_releases.clone())))
            // `registerWorktreeCacheCleanups` (`daemon.mjs`): a removed worktree leaves no turn-review shadow or code-graph cache.
            .with_root_cleanup(Arc::new(crate::worktree_cache_cleanups::TurnSnapshotCleanup::new(turn_review.clone())))
            .with_root_cleanup(Arc::new(crate::worktree_cache_cleanups::CodeGraphCleanup::new(
                code_graph_host.clone(),
                code_graph_dir.clone(),
                b.tokens.maintenance_io,
            )))
            .with_root_cleanup(Arc::new(trusted_root_cleanup))
            .with_settings(Arc::new(easyhub_core_config::config::ConfigWorktreeSettings::new(config.clone())))
            .with_activity(Arc::new(easyhub_scm::worktree::activity::Activity::new(&b.data_dir))),
    );
    let snapshot_cleanups = easyhub_core_session::session::worktree::SnapshotCleanups::new();
    // The sessions the worktree jobs and the workspaces ask about (wu-scm-10), and the live-session ids, each ONE value shared by `WorktreeMaintenance`,
    // `SessionWorkspaces` and `ProjectService`. `live` reads the late directory: `LateDirectory` is in `verify_bound`; an unbound read must never answer
    // "no live sessions" (maintenance could then reclaim a live worktree), and `verify_bound` makes it unreachable.
    let worktree_sessions: Arc<dyn easyhub_scm::worktree::maintenance::SessionSource> =
        Arc::new(easyhub_core_session::session::worktree::worktree_sessions::StoredWorktreeSessions::new(
            stored_sessions.clone(),
            b.shell_control.tasks().clone(),
            archive_states.clone(),
        ));
    let live_ids: Arc<dyn Fn() -> Vec<String> + Send + Sync> = {
        let late = late.clone();
        Arc::new(move || {
            late.directory().expect("session directory bound (compose::verify_bound)").loaded_ids().into_iter().map(|id| id.as_str().to_owned()).collect()
        })
    };
    let worktree_maintenance = Arc::new(easyhub_core_session::session::worktree::worktree_maintenance::WorktreeMaintenance::new(
        worktrees.clone(),
        worktree_sessions.clone(),
        {
            let ids = live_ids.clone();
            Arc::new(move || ids().into_iter().collect())
        },
        snapshot_cleanups.cancel_hook(),
    ));
    // ---- the built-in file, process, git and web tools (prompt-seed-1 §2) ------------------------------------------------------------------------------
    // Node's `BUILTIN_TOOLS` in its order (`builtin-tools.mjs:95`: read, edit, shell, git, github, task, grep, glob, find, list), then `PATCH_TOOL_DEFS` (`apply_patch`), then the web defs
    // (`collectStandaloneToolDefs`: web_search, web_fetch, local_fetch, image_fetch), after `code_graph`; the surfaces sort them into route order (`session_tools::route_rank`).
    // `read`, `edit` and `apply_patch` share the ONE `ReadState`; `shell` and `task` the ONE `ExecRuntime`; `git` the engine's repository locks and the ONE `Worktrees`.
    // Not here: `recall` and `memory`, which have no `Tool` implementation anywhere in the tree.
    let ext_pool: Arc<dyn easyhub_core_api::domain::ext::ExtPool> = b.ext_host.clone();
    let image_resizer: Arc<dyn easyhub_core_api::domain::ext::ImageResizer> = Arc::new(easyhub_exthost::ExtImageCodec::new(ext_pool.clone()));
    tool_pool.push(Arc::new(easyhub_tools::fs::ReadTool::new(Some(ext_pool), Some(image_resizer)).with_state(read_state.clone())));
    tool_pool.push(Arc::new(easyhub_tools::fs::EditTool::new().with_state(read_state.clone())));
    tool_pool.push(Arc::new(easyhub_tools::fs::WriteTool::new().with_state(read_state.clone())));
    // The shell is shared, so the foreign command names (`bash`, `run`) run the same tool.
    let shell = Arc::new(easyhub_tools::exec::ShellTool::new(b.exec.clone()));
    tool_pool.extend(easyhub_tools::exec::ForeignShellTool::of(&shell));
    tool_pool.push(shell);
    tool_pool.push(Arc::new(easyhub_tools::git::GitTool::with_locks(scm.locks.clone()).with_worktrees(Arc::new(easyhub_tools::git::WorktreeServices {
        worktrees: worktrees.clone(),
        stored: worktree_sessions.clone(),
        live: {
            let ids = live_ids.clone();
            Arc::new(move || ids().into_iter().collect())
        },
        sessions: late_workspaces.clone(), // bound right after `SessionWorkspaces` is built; in `verify_bound`
    }))));
    // The agent's `github` is the desktop's GitHub client (one write queue per repository), its raw results kept in the data directory.
    tool_pool.push(Arc::new(easyhub_tools::github::GithubTool::new(scm.github.clone(), Some(b.data_dir.clone()))));
    // `task` also lists, reads, waits for and cancels the agent tasks (the job board's rows), as Node's did, and the tool calls
    // that went on in the background.
    tool_pool.push(Arc::new(
        easyhub_tools::exec::TaskTool::new(b.exec.clone()).with_agent_tasks(Arc::new(job_board.clone())).with_agent_tasks(Arc::new(call_board.clone())),
    ));
    tool_pool.push(Arc::new(easyhub_tools::fs::GrepTool::new()));
    tool_pool.push(Arc::new(easyhub_tools::fs::GlobTool::new()));
    tool_pool.push(Arc::new(easyhub_tools::fs::FindTool::new()));
    tool_pool.push(Arc::new(easyhub_tools::fs::ListTool::new()));
    tool_pool.push(Arc::new(easyhub_tools::fs::ApplyPatchTool::new().with_state(read_state.clone())));
    // The web tools over one `WebService`: pages render in the shared render browser, and the page and search caches persist in `cache.local.json` of the data directory (`web-search/lib/config.mjs`).
    // `search` stays unset: the hosted search needs a `SearchHost` (the live Main route and the asking session), which has no implementation in the tree yet, so `web_search` answers Node's
    // "web search provider unavailable" (`web/search.rs`); `web_fetch`, `local_fetch` and `image_fetch` do not depend on it.
    let web_lanes = easyhub_tools::web::WebLanes { extract: b.tokens.cpu_interactive, dns: b.tokens.interactive_io };
    let page_extractor: Arc<dyn easyhub_tools::web::PageExtractor> = Arc::new(easyhub_tools::web::HostExtractor::new(b.ext_host.clone()));
    let page_renderer: Arc<dyn easyhub_tools::web::PageRenderer> =
        easyhub_tools::web::BrowserRenderer::extracting_with(Arc::new(b.ext_host.render_browser()), &build_version, web_lanes, page_extractor.clone())
            .map_err(|e| ComposeError::Config(format!("the web page renderer could not be built: {e}")))?;
    let mut web_config = easyhub_tools::web::WebConfig::new(build_version.clone(), web_lanes);
    web_config.renderer = Some(page_renderer);
    web_config.extractor = Some(page_extractor);
    web_config.cache_file = Some(easyhub_tools::web::CacheFile { path: b.data_dir.join("cache.local.json"), lane: b.tokens.maintenance_io });
    // The hosted web search (`createNativeWebSearch`, `boot/providers.mjs:201-222`): one host for every thread; the asking thread picks the route cell and the session.
    let search_host = Arc::new(easyhub_core_domains::domains::ai_admin::web_search_host::RegistrySearchHost {
        cells: routes.clone() as Arc<dyn easyhub_core_ports::ports::route::LiveRoute>, // the route cell of every conversation (the one `routes`)
        config: config.clone(),
        catalog: b.catalog.clone(),
        facts: provider_facts.clone(),
    });
    let search_usage = easyhub_tools::web::NativeSearchUsageSinks::new();
    let search_sender = easyhub_tools::web::ProviderSearchSender::with_acp(
        search_host.clone(),
        easyhub_tools::web::SenderDeps {
            broker: broker.clone(), // the one broker (`broker.admission()` lanes, shared with the main sends)
            pricing: Arc::new(easyhub_ai::catalog::CatalogPricing(b.catalog.clone())),
            ledger: Some(usage_sink.clone()), // the one ledger source, asked per row
            sinks: search_usage.clone(),      // the registry the runs register their turn in (`TurnPathParts.search_usage`)
            lane: easyhub_tools::web::SenderDeps::default_lane(&broker),
            account: Arc::new(account_store.clone()), // the roster each row's account is read from
            now: easyhub_tools::web::SenderDeps::system_clock(),
        },
        easyhub_acp::search::AgentWebSearch::new(acp_agents.clone()),
    );
    let hosted_search: Arc<dyn easyhub_tools::web::NativeWebSearch> =
        easyhub_tools::web::HostedWebSearch::new(easyhub_tools::web::ConfiguredSearchRoutes::new(search_host), search_sender);
    web_config.search = Some(hosted_search);
    let web = easyhub_tools::web::WebService::new(web_config).map_err(|e| ComposeError::Config(format!("the web tools could not be built: {e}")))?;
    tool_pool.extend(web.tools());
    // After `tools(..)` (the pool holds `explore`, which holds the host) and after the last read-only tool is registered: `bind` keeps one snapshot, and Node's
    // `readOnlyFilesystemTools()` (`tool-resolution.mjs:96`) is `code_graph, find, glob, list, grep, read`.
    explorer_host.bind(&tool_pool);
    tool_pool.extend(memory.tools(Arc::new(crate::memory_callers::ThreadMemoryCallers::new(
        Arc::new(crate::late_session::LateCallerSessions(late.clone())),
        mcp.callers.clone(),
        held_home.clone(),
    ))));
    (
        catalog_index,
        archive_states,
        start_notices,
        store_threads,
        sensitive_marks,
        mark_rewrites,
        session_lanes,
        stored_sessions,
        late_cycle_llm,
        memory,
        skip_memory,
        session_search,
        pending,
        worktrees,
        snapshot_cleanups,
        worktree_sessions,
        live_ids,
        worktree_maintenance,
        web_lanes,
        search_usage,
        web,
    )
}
