{
    // ---- 10b. the post-directory domain stage: the two seams that read the directory ----
    let composed = compose_domains_post(
        &domain_inputs,
        PostSeams {
            session_attachments: Arc::new(easyhub_core_session::session::attachments::DesktopAttachmentHost::new(directory.clone(), blobs.clone(), &b.tokens)),
            // The import service moves into this stage (follow-up after wp-svc-misc-26/28/29): plain build order, no late cell.
            import_sessions: Arc::new(easyhub_core_session::session::import_sessions::DirectoryImportSessions::new(
                directory.clone(),
                Arc::new(catalog_index.clone()),
                route_context.clone(),
                clock.clone(),
                session_search.clone(),
            )),
            doctor: crate::domain_seams::doctor::DaemonDoctorHost::new(crate::domain_seams::doctor::DoctorInputs {
                data_dir: b.data_dir.clone(),
                package_root: b.package_root.clone(),
                runtime: crate::domain_seams::doctor::ScriptRuntime { program: b.js_runtime.program.clone(), electron: b.js_runtime.electron },
                io: b.tokens.maintenance_io,
                providers: provider_setup.clone(),
                routes: config_hosts.clone(),
                channel_runtime: channel_runtime.clone(),
                channel_admin: channel_admin.clone(),
                hooks: hook_status.clone(),
                bridge: bridges.clone(),
                live: live_surface.clone(),
            }),
        },
        pre,
    )
    .await
    .map_err(ComposeError::ComposeDomains)?;
    boot.boot_mark("domains-composed");

    // ---- 11. register every service (registration-inventory.md); no `MockDomain`: what nobody claims is `ComposeError::Unclaimed` ----
    let mut builder = easyhub_core_domains::domains::DomainsBuilder::new();
    for service in composed.services.iter().chain(mcp.services.iter()) {
        builder.register(service.clone())?;
    }
    // The workspace (fs, lsp, project*, search, transfer, git/review parts) and the document preview.
    let workspace = easyhub_workspace::service::WorkspaceService::new(easyhub_workspace::service::Deps {
        lanes: easyhub_workspace::lanes::Lanes {
            interactive: b.tokens.interactive_io,
            durability: b.tokens.durability_io,
            maintenance: b.tokens.maintenance_io,
            cpu_bulk: b.tokens.cpu_bulk,
        },
        feeds: b.scoped_feeds.clone(),
        processes: b.process_manager.clone(),
        tracked: Arc::new(easyhub_scm::tracked::GixTrackedFiles::new(b.tokens.maintenance_io)),
        state: b.core_state.clone(),
        recovery_dir: b.data_dir.join(easyhub_workspace::recovery::JOURNALS_DIR),
        user_data_dir: b.user_data_dir.clone(),
        sources: composed.transfer_sources.clone(),
        code_graph: Some(Arc::new(easyhub_tools::code_graph::WorkspaceCodeGraph::new(code_graph.clone()))), // code-graph-adapter-1: the SAME `Arc<CodeGraphTool>` the pool registers
        turn_review: Some(turn_review.clone() as Arc<dyn easyhub_core_api::turn_review::TurnReviewApi>),
        releases: folder_releases.clone(),
        upload_chunk_bytes: b.limits.max_blob_put_chunk_bytes,
        secret_folders: vec![easyhub_home.clone(), b.data_dir.clone()],
    })
    .map_err(ComposeError::Workspace)?;
    reuses.bind_watcher(workspace.watcher());
    workspace.spawn_idle_sweeper(); // abandoned uploads go at their idle deadline, as Node's per-upload timer
    workspace.set_task_folder(workspace_task_folder);
    workspace.set_user_markdown_view({
        let config = config.clone();
        Arc::new(move || config.markdown_default_view())
    });
    // A paired phone's one-file grants (SPEC.md R44, DS 4.7): held per paired credential, and a conversation that left the
    // catalog ends its grants (Node's `sessionRemoved`).
    let phone_grants = Arc::new(easyhub_workspace::grants::GrantStore::new(
        Arc::new(easyhub_workspace::transfer::SystemClock),
        Arc::new(CatalogSessions {
            sessions: Arc::new(catalog_index.clone()),
            media: Arc::new(easyhub_services::media::MediaStore::new(&b.data_dir, b.tokens.durability_io)),
        }),
    ));
    thread_deletions
        .on_gone({
            let (workspace, input) = (workspace.clone(), notifier_input.clone());
            Arc::new(move |session: &str| {
                workspace.session_removed(session);
                if let Some(input) = input.get() {
                    input.row_gone(session);
                }
            })
        })
        .map_err(|()| ComposeError::AlreadyBound("thread deletions"))?;
    workspace.set_host(b.host.clone());
    workspace.set_phone_grants(phone_grants.clone(), crate::domain_seams::remote::phone_credential(built_remote.registry.clone()));
    // The relay media lane's sources: the gallery, a phone's download leases and its project-file preview leases.
    built_remote.runtime.set_media_sources(Arc::new(crate::compose_media_lease::WorkspaceMediaSources::new(workspace.clone(), media_service.clone())));
    // s1-ws-wire: the desktop file grants and the core page server (`projectFs/grant/*`, `projectFs/localPage/*`).
    crate::compose_desktop_files::compose_desktop_files(&workspace, &b.data_dir);
    // An unpair ends the device's grants, transfers and browser streams at once and, once the relay confirmed it, its notification
    // preferences. The live view is composed below and fills its slot then.
    let live_view_slot: Arc<std::sync::OnceLock<std::sync::Weak<crate::live_view::LiveViewService>>> = Arc::default();
    built_remote
        .events
        .bind(Arc::new(crate::domain_seams::remote::PairedDeviceCleanup {
            grants: phone_grants.clone(),
            registry: built_remote.registry.clone(),
            end_transfers: {
                let workspace = workspace.clone();
                Arc::new(move |owner| workspace.revoke_device(owner))
            },
            end_downloads: {
                let workspace = workspace.clone();
                Arc::new(move || workspace.revoke_all_downloads())
            },
            config: config.clone(),
            live_view: live_view_slot.clone(),
        }))
        .map_err(|_| ComposeError::AlreadyBound("device cleanup"))?;
    builder.register(workspace.clone() as Arc<dyn easyhub_core_api::service::DomainService>)?;
    builder.register(Arc::new(easyhub_core_domains::domains::migrate_profile::MigrateProfileService::new(
        b.data_dir.clone(),
        easyhub_home.clone(),
        b.user_data_dir.clone(),
        config.clone(),
        &b.tokens,
    )))?; // `migrate/profile/*`
    builder.register(Arc::new(easyhub_core_domains::domains::desktop_residual::DesktopResidualService::new(
        Arc::new(easyhub_core_session::session::attachments::DesktopAttachmentHost::new(directory.clone(), blobs.clone(), &b.tokens)),
        &b.tokens,
    )))?; // `desktop/link/*`, `desktop/attachment/*`, `desktop/workflowConfig/read`, `desktop/fonts/list`
    builder.register(Arc::new(easyhub_core_domains::domains::desktop_residual_b::DesktopResidualBService::new(
        Arc::new(easyhub_core_session::session::attachments::DesktopAttachmentHost::new(directory.clone(), blobs.clone(), &b.tokens)),
        Arc::new(easyhub_exthost::ExtImageCodec::new(b.ext_host.clone())),
        &b.tokens,
        b.data_dir.clone(),
    )))?; // `desktop/localLink/open`, `desktop/attachment/write|thumbnail`, `desktop/launchVersion/*`, `desktop/modelBootstrap/read`, `desktop/nativeToolCache/gc`, `desktop/userFile/write`, `desktop/computer/inputAccess/request`
    // `desktopPet/state/*`: the pet's stored settings at `<D>/desktop/desktop-pet.json`; the first read copies the recorded Electron
    // profile's file there (create-only, the old file kept); a write is announced as `desktopPet/state/changed` on the app feed.
    builder.register(Arc::new(easyhub_core_domains::domains::desktop_pet::DesktopPetService::new(
        b.data_dir.clone(),
        {
            let data_dir = b.data_dir.clone();
            Arc::new(move |lane| easyhub_core_domains::domains::migrate_profile::recorded_profile_dir(lane, &data_dir))
        },
        {
            let config = config.clone();
            Arc::new(move |prefs: &easyhub_app_protocol::v2::desktop_pet::DesktopPetPrefs| {
                let params = easyhub_app_protocol::v2::desktop_pet::DesktopPetStateChangedParams { prefs: prefs.clone() };
                if let Ok(params) = serde_json::to_value(params) {
                    config.announce("desktopPet/state/changed", params);
                }
            })
        },
        &b.tokens,
    )))?;
    // A phone's pages: a registered project's entry or its device's granted file (the workspace's catalog and grant
    // store), or a visualize pane's own file (the tabs the desktop set).
    let page_documents = Arc::new(
        easyhub_exthost::DocumentService::new(b.ext_host.clone(), b.user_data_dir.to_string_lossy().into_owned())
            .with_relay_scope(Arc::new(crate::domain_seams::relay_files::WorkspaceRelayFiles(workspace.clone())), visualize_panes.clone()),
    );
    // A phone's reads of a visualize pane (`visualize/command`): its files through the workspace, its pages through this service.
    visualize_panes.bind_files(Arc::new(crate::domain_seams::relay_files::WorkspacePaneFiles(workspace.clone())));
    visualize_panes.bind_pages(page_documents.clone());
    builder.register(page_documents)?;
    builder.register(secret.service.clone())?; // `approval/provideSecret`: the same `SecretSlots` as `SecretFill`
    builder.register(Arc::new(easyhub_core_session::session::secret_input::HumanOnlyService::new(human_only)))?; // `host/humanOnly/*`: the desktop's holds on the one human-only lock
    builder.register(Arc::new(crate::takeover_port::TakeoverReadyService::new(takeover.clone()).with_secret_slots(secret.slots.clone())))?; // `takeover/ready`: the takeover card and the sign-in window ask whether the person may act
    builder.register(Arc::new(crate::statusline_port::StatuslineService::new(
        b.data_dir.clone(),
        crate::statusline_port::StatuslineService::claude_config_dir(&|name| (b.env)(name).map(std::ffi::OsString::from), std::env::home_dir()),
        b.catalog.clone(),
        gateway_usage.clone(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |elapsed| elapsed.as_millis() as f64),
        b.tokens.interactive_io,
    )))?; // `statusline/read`: the footer's route status and limits (the one `GatewayUsage` the route spend is shared with)
    builder.register(Arc::new(easyhub_tools::orch::status::ToolsService::new(tool_surface.clone())))?; // `tools/*`
    let scm_service = easyhub_scm::service::ScmService::new(
        scm.clone(),
        b.scoped_feeds.clone(),
        state.publisher.clone(),
        Arc::new(easyhub_core_config::config::seams::ConfigFeatureGate::new(config.clone())),
        turn_review.clone(), // `review/diff/get` of a turn or session: Node's turn-review reads
        Arc::new(crate::compose_domains::HeaderCwds(late_headers.clone())),
    );
    scm_service.watch_folders(core_watcher.clone(), &git_watch_sink); // each `git/watch` follows its work tree on the core's one watcher
    // A completed Git install is the change signal of `toolModules.git`'s local Git: the host tick has the section read it again.
    scm_service.on_git_installed({
        let tick = b.models.tick.clone();
        Arc::new(move || tick.bump())
    });
    builder.register(Arc::new(easyhub_scm::service::ScmHandle(scm_service.clone())))?;
    // PC access: the one secure-desktop installer over the bridge executable (Node: `secureDesktopExePath`: `native-tools/` of the package, else the crate's release build).
    let secure_desktop_exe = {
        let exists = easyhub_core::run_host::native_tools::FileServiceExists { files: b.files.clone(), lane: b.tokens.interactive_io };
        let packaged = b.package_root.join("native-tools").join("easyhub-secure-desktop.exe");
        if easyhub_core::run_host::native_tools::PathExists::exists(&exists, &packaged).await {
            packaged
        } else {
            b.package_root.join("native").join("easyhub-secure-desktop").join("target").join("release").join("easyhub-secure-desktop.exe")
        }
    };
    // PC access is built before remote access: an unpair runs in its queue (g25-fu-x) and the runtime's events reach it.
    // The phone's screen control installs the secure-desktop helper through the same installer instance (one admin action at a time).
    let (pc_installer, pc_helper) = crate::compose_screen::installer(secure_desktop_exe);
    let pc_access = Arc::new(easyhub_core_domains::domains::pc_access::PcAccessService::new(
        pc_installer,
        Arc::new(easyhub_core_domains::domains::pc_access::RuntimeRoster(built_remote.runtime.clone())),
    ));
    // A delivered controller key is enrolled (delegated, no prompt) and an owed revocation is revoked: REMOTE_CONTROLLER_KEY_DELIVERED_EVENT / REMOTE_CONTROLLER_KEYS_OWED_EVENT of the desktop.
    built_remote.events.bind_pc_access(pc_access.clone()).map_err(|_| ComposeError::AlreadyBound("PC access events"))?;
    // The relay's refusal of an oversize frame is announced on the app feed as ui/relayPayloadRefused {bytes, limit} (Node's relay-payload-refused).
    let app_announcer = config.clone();
    built_remote
        .events
        .bind_app_feed(Arc::new(move |method, params| app_announcer.announce(method, params)))
        .map_err(|_| ComposeError::AlreadyBound("app feed of the remote events"))?;
    built_remote.events.bind_log(b.log.line_log()).map_err(|_| ComposeError::AlreadyBound("daemon log of the remote events"))?;
    builder.register(Arc::new(
        easyhub_core_domains::domains::remote_access::RemoteAccessService::new(
            built_remote.runtime.clone(),
            built_remote.registry.clone(),
            domain_inputs.scopes.scopes("remoteAccess").map_err(ComposeError::ComposeDomains)?,
        )
        .with_pc_access(pc_access.clone()),
    ))?;
    builder.register(pc_access.clone())?;
    // computer/userControl (the Computer Use pill), computer/pointerReleased and dev/computer/run (s3-13, g25-fu-cu-b: a `test-hooks`
    // build started with EASYHUBD_TEST_HOOKS=1 serves the harness over the pool; the name stays in SERVICE_PENDING: an ordinary start
    // registers nothing for it).
    computer.register(&mut builder)?;
    // s3-bridge-core: `computer/bridge/run|abort`, only where a computer pool exists (the names stay in SERVICE_PENDING for a start without one).
    if let Some(pool) = &computer_pool {
        builder.register(Arc::new(easyhub_tools::desktop::computer_bridge_run::ComputerBridgeRun::new(
            Arc::new(crate::compose_computer_bridge::PoolBridgeHost(pool.clone())),
            Arc::new(crate::compose_computer_bridge::FillBridgeSecrets { fill: fill.clone(), redactor: redactor.clone() }),
            Arc::new(crate::compose_computer_bridge::RegistryBridgeSavedLogins(saved_logins.clone())),
            Arc::new(crate::compose_computer::CoreComputerBlobs::new(blobs.clone(), b.tokens.interactive_io)),
            bridge_fill_turns.clone(),
        )))?;
    }
    builder.register(screen.clone())?;
    builder.register(Arc::new(easyhub_core_domains::notify::timeline::ConnectionTimeline::new(built_remote.registry.clone(), {
        let log = b.log.clone();
        Arc::new(move |line: &str| log.console("info", line))
    })))?;
    builder.register(Arc::new(easyhub_core_domains::notify::service::NotifyService::new(
        notify_engine.clone(),
        audience.clone(),
        b.host.clone(),
        push_sink.clone(),
        domain_inputs.scopes.scopes("notify").map_err(ComposeError::ComposeDomains)?,
    )))?;
    // process/* and terminal/* over the one manager and feeds built with the pool; `ui/newTab/created` and `ui/terminalRun/claimed` reach the one `PendingWaits`.
    builder.register(easyhub_spawn::service::ProcessService::new(b.local_processes.clone(), process_feeds.clone()))?;
    builder.register(terminal.clone())?;
    builder.register(Arc::new(pending_waits.clone()))?;
    // Rooms (spec desktop-services §9, flip-rooms-3/-4/-6/-7/-8): ONE `RoomCalls` over the live rooms is both the `RoomService` runner (`CallsRunner`) and the home delivery's relay
    // (`MemberRelay`). The republish closures of the daemon port read `RoomSummaries`, which is built after the rooms (a cycle through `ThreadListService`): the late cell `LateRoomSummaries`.
    let late_room_summaries = Arc::new(crate::late_session::LateRoomSummaries::default());
    let rooms = Arc::new(easyhub_core_rooms::rooms::records::Rooms::new(easyhub_core_rooms::rooms::store::StateRoomStore::new(b.core_state.clone())));
    // Node's one `lastArchiveStamp`, which the host's archive and the rooms' share (`ArchiveStamps`).
    let archive_stamps: Arc<easyhub_core_session::session::thread_settings::ArchiveStamps> = Arc::default();
    let room_sessions = Arc::new(
        easyhub_core::run_host::directory_sessions::DirectorySessions::new(directory.clone(), threads.clone())
            .with_archive_stamps(archive_stamps.clone())
            .with_routes(late_route_session.clone()),
    );
    boot.boot_mark("before-room-hidden-import");
    let hidden_import = {
        let (room_sessions, data_dir, io) = (room_sessions.clone(), b.data_dir.clone(), b.tokens.interactive_io);
        async move {
            if let Err(error) = room_sessions.import_node_hidden(data_dir, io).await {
                tracing::warn!("[session-hidden] the Node daemon's hidden set was not imported: {error:?}");
            }
        }
    };
    // The import reads and marks each hidden session, and a session owed its rows answers once its repair ends: while the
    // index owes projections it runs behind the serving core. Cut off, it runs again at the next start.
    if catalog_index.owes_projection() {
        let log = b.log.clone();
        drop(easyhub_rt::spawn("room-hidden-import", easyhub_rt::TaskClass::Work, async move {
            hidden_import.await;
            log.boot_mark("room-hidden-import-attempted");
        }));
    } else {
        hidden_import.await;
        boot.boot_mark("room-hidden-import-attempted");
    }
    // Node's supervisor step logs one line per step with `process.stderr.write` (`room-supervisor-completion.mjs` default `log`): the daemon's raw stderr.
    let maintainer = Arc::new(easyhub_core_rooms::rooms::maintainer::RouteMaintainer::new(
        Arc::new(easyhub_core::run_host::summary_routes::SummaryRoutes::new(
            summaries.host(&easyhub_core_api::ids::ThreadId::from("room-supervisor"), &easyhub_store::schema::record::Header::new()),
        )),
        {
            let log = b.log.clone();
            Arc::new(move |chunk: &str| log.raw(chunk))
        },
    ));
    // Node's rooms log (`agent-rooms.ts:190`) is `console.warn("[easyhub-rooms] <line>")` in the desktop main process. Rooms live in the core (spec §9), so it is the
    // daemon's `console.warn`, which `installRedirect` (`daemon.mjs:844`) writes as `[<ISO>] [console.warn] [easyhub-rooms] <line>`: `console_warn_sink()` (wp-ai-svc-35), no `[daemon]` tag.
    let room_log: Arc<dyn Fn(&str) + Send + Sync> = {
        let warn = b.log.console_warn_sink();
        Arc::new(move |line| warn(&format!("[easyhub-rooms] {line}")))
    };
    let room_approvals = Arc::new(easyhub_core::run_host::room_approvals::SessionRoomApprovals::new(directory.clone(), handoff_hub.clone())); // its room summaries are bound below, once they exist
    let live_rooms = easyhub_core_rooms::rooms::live::LiveRooms::new(
        rooms.clone(),
        easyhub_core_rooms::rooms::live::RoomPorts {
            // `DirectoryRoomDaemon` (flip-rooms-6): the log's rows, the members' turns and snapshots, abort; `republish` / `republish_catalog` are the summaries'.
            daemon: Arc::new(easyhub_core::run_host::room_daemon::DirectoryRoomDaemon::new(directory.clone(), {
                let summaries = late_room_summaries.clone();
                Arc::new(move || summaries.republish())
            })),
            approvals: room_approvals.clone(),
            labels: Arc::new(easyhub_core::run_host::room_labels::DefinitionLabels::new(definition_names.clone())), // flip-rooms-7
            files: Arc::new(easyhub_core::run_host::room_files::SessionFiles::new(
                // flip-rooms-8
                directory.clone(),
                b.tokens.durability_io,
                b.data_dir.clone(),
                sensitive_scopes.clone(),
                documents.clone(),
                room_log.clone(),
            )),
            sessions: room_sessions.clone(),
            catalog: agents.clone(),
            maintainer: maintainer.clone(),
            preview: Arc::new(|text: &str| easyhub_core_rooms::rooms::preview::plain_preview_text(text)), // flip-rooms-9
            log: room_log.clone(),
            now: now_ms.clone(),
        },
    );
    let room_calls = easyhub_core_rooms::rooms::calls::RoomCalls::new(
        Arc::new(easyhub_core_rooms::rooms::exchange_run::ExchangeRunner::new(live_rooms.clone())),
        room_log.clone(),
    );
    let _ = late_live_rooms.set(Arc::downgrade(&live_rooms));
    live_rooms.bind_relays(Arc::new({
        let calls = Arc::downgrade(&room_calls);
        move |room: &str, error: &str| {
            if let Some(calls) = calls.upgrade() {
                calls.fail_relays(room, error)
            }
        }
    }));
    let room_runner = Arc::new(easyhub_core_rooms::rooms::runner::CallsRunner::new(room_calls.clone(), live_rooms.clone()));
    late_room_members.bind(&live_rooms).map_err(|_| ComposeError::AlreadyBound("room members"))?;
    late_room_members
        .bind_stop(Arc::new({
            let calls = Arc::downgrade(&room_calls);
            move |room: &str| match calls.upgrade() {
                Some(calls) => calls.stop_ticket(room).into_parts(),
                None => (false, Box::pin(async { Ok(()) }) as easyhub_core_rooms::rooms::calls::StopSaved),
            }
        }))
        .map_err(|_| ComposeError::AlreadyBound("room stop"))?;
    // The thread list with the room rows, and the room summaries over it (wp-session-32).
    let room_rows: Arc<dyn easyhub_core_session::session::thread_list::ListRooms> =
        Arc::new(easyhub_core::run_host::room_list::RoomListRows::new(rooms.clone(), room_runner.clone(), definition_names.clone()));
    // `BotWork` (also the report host's bot-work registry): its `on_change` republishes the session's row (flip-agent-worlds-7), through a cell bound once the list service exists.
    let bot_summaries = easyhub_core::run_host::bot_work_summaries::BotWorkSummaries::new();
    let bot_work = Arc::new(easyhub_services::task_reports::host::BotWork::new({
        let summaries = bot_summaries.clone();
        Arc::new(move |session: &str| summaries.changed(session))
    }));
    let list_overlay = Arc::new(easyhub_core_session::session::thread_list::LiveListOverlay::new(directory.clone(), bot_work.clone())); // wp-session-37: the overlay reads the directory's handles and `bot_work.by_session()`
    let catalog_handle = Arc::new(catalog_index.clone()); // the handle the idle sweep and the heartbeat's catalog read (Node listSessionCatalog)
    late_listing
        .bind(Arc::new(easyhub_core::run_host::tool_pool::session_control::StoreListing::new(
            catalog_handle.clone(),
            list_overlay.clone(),
            directory.clone(),
            agent_pool.clone(),
            now_ms.clone(),
        )))
        .map_err(ComposeError::AlreadyBound)?;
    let thread_list =
        Arc::new(easyhub_core_session::session::thread_list::ThreadListService::new(catalog_handle.clone(), list_overlay.clone(), room_rows, agents.clone()));
    thread_list.fence(store_threads.clone()); // a list is never older than a write whose reply or notification has gone out
    late_list_catalog.bind(thread_list.clone()).map_err(|_| ComposeError::AlreadyBound("session list catalog"))?;
    // A session counts as seen when a published catalog lists it (Node's seenSessions); the downloads of one that leaves the catalog end in the
    // step its `thread/deleted` is published (`ThreadDeletions`).
    thread_list.observe(phone_grants.clone());
    thread_list.on_row(Arc::new({
        let input = notifier_input.clone();
        move |row: &easyhub_protocol::ThreadSummary| {
            if let Some(input) = input.get() {
                input.row(row.clone());
            }
        }
    }));
    // Subscribe before seeding persisted idle sessions; announce() only covers later changes.
    // Composition has not started serving requests yet, so the initial rows precede live client work.
    boot.boot_mark("before-notifier-catalog-seed");
    let seed = {
        let (thread_list, input, log) = (thread_list.clone(), session_notifier.input(), b.log.line_log());
        async move {
            let mut notification_cursor: Option<String> = None;
            loop {
                let page = match thread_list.summaries_page(notification_cursor.clone(), 256).await {
                    Ok(page) => page,
                    Err(error) => {
                        log(&format!("[easyhub-turn-notification] initial catalog failed: {error}"));
                        break;
                    }
                };
                for summary in page.rows {
                    input.row(summary);
                }
                for (id, error) in page.failed {
                    log(&format!("[easyhub-turn-notification] initial row {} failed: {error}", id.as_str()));
                }
                let next = page.next;
                if next.is_none() {
                    break;
                }
                if next == notification_cursor {
                    log("[easyhub-turn-notification] initial catalog cursor did not advance");
                    break;
                }
                notification_cursor = next;
            }
        }
    };
    // A page of the catalog rests on every session: while the index still owes projections (a rebuild, the repairs of a
    // start) it waits for them all, and the start does not wait with it. The seed then runs behind the serving core, once
    // the catalog is whole; the rows the repairs write meanwhile reach the notifier as any other row change does.
    if catalog_index.owes_projection() {
        let log = b.log.clone();
        drop(easyhub_rt::spawn("notifier-catalog-seed", easyhub_rt::TaskClass::Work, async move {
            seed.await;
            log.boot_mark("notifier-catalog-seed-ended");
        }));
    } else {
        seed.await;
        boot.boot_mark("notifier-catalog-seed-ended");
    }
    let heartbeat = easyhub_core::run_host::heartbeat_parts::production_heartbeat(easyhub_core::run_host::heartbeat_parts::HeartbeatHolds {
        clock: channel_clock.clone(),
        store: heartbeat_store.clone(),
        activity: user_activity.clone(),
        settings: easyhub_core_config::config::Settings::with_process_env(config.clone(), settings_effects.clone()),
        agents: routine_agents.clone(),
        directory: directory.clone(),
        summaries: summaries.clone(),
        delivery: home_delivery.clone(),
        catalog: Arc::new(easyhub_core_session::session::heartbeat_catalog::StoredSessionCatalog::new(catalog_handle.clone(), list_overlay.clone())),
        held: held_requests.clone(),
        records: routine_records.clone(),
        routines: routines.clone(),
        wake_host: Arc::new(easyhub_core_session::session::heartbeat_host::SessionWakeHost::new(
            directory.clone(),
            session_close.clone(),
            route_context.clone(),
            home_delivery.clone(),
        )),
        marks: heartbeats.clone(),
    });
    bot_summaries.bind(thread_list.clone(), b.sections.clone()).map_err(|_| ComposeError::AlreadyBound("bot work summaries"))?;
    // The index writer's row writes reach the app feed: `thread/started`, `thread/summary/updated`, `thread/deleted` (Node's roster push).
    let room_publication = easyhub_core::run_host::room_publication::wire(
        thread_list.clone(),
        b.sections.clone(),
        thread_deletions.clone(),
        agents.clone(),
        &catalog_index,
        directory.clone(),
        room_sessions.clone(),
    )
    .map_err(|_| ComposeError::AlreadyBound("thread edges"))?;
    let (room_summaries, room_host) = (room_publication.summaries, room_publication.host);
    // A call that answers after its session's row is on the app feed waits for the index's projection, then the edge it reported.
    let rows_published: Arc<dyn easyhub_core_session::session::thread_edges::RowsPublished> =
        Arc::new(easyhub_core_session::session::thread_edges::IndexRowsPublished { fence: store_threads.clone(), edges: room_publication.edges });
    late_room_summaries.bind(room_summaries.clone()).map_err(|_| ComposeError::AlreadyBound("room summaries"))?;
    room_approvals.bind_summaries(room_summaries.clone()).map_err(|_| ComposeError::AlreadyBound("room approvals summaries"))?;
    // The rooms' first load (`agent-rooms.ts:353-362` `ready`), which every room call, a member forgotten and a member's relay await first: the rooms
    // are hosted and members whose definition is proven deleted leave (`pruneDeleted`). A failed one is forgotten; the next caller loads again.
    let rooms_ready = easyhub_core_rooms::rooms::ready::RoomsReady::new();
    // The room ports a deleted agent leaves (the agent deletion's below, and the rooms' first load's).
    let home_rooms = Arc::new(easyhub_core_rooms::rooms::sessions::SessionHomePorts::new(
        mcp.agents.clone(),
        room_sessions.clone(),
        rooms.clone(),
        room_host.clone(),
        room_runner.clone(),
        rooms_ready.clone(),
    ));
    rooms_ready
        .bind({
            let (live, rooms, homes, log) = (live_rooms.clone(), rooms.clone(), Arc::downgrade(&home_rooms), room_log.clone());
            let sessions = b.cutover.as_ref().map(|cutover| cutover.sessions_bound.clone());
            let closing = close_requested.clone();
            move || {
                let (live, rooms, homes, log) = (live.clone(), rooms.clone(), homes.clone(), log.clone());
                let (sessions, closing) = (sessions.clone(), closing.clone());
                async move {
                    if let Some(sessions) = sessions {
                        tokio::select! {
                            () = sessions.cancelled() => {}
                            () = closing.cancelled() => return Err(easyhub_core_rooms::rooms::RoomError::Port("the core is stopping before session migration is ready".into())),
                        }
                    }
                    live.host_loaded(&rooms).await?;
                    let Some(homes) = homes.upgrade() else { return Ok(()) };
                    homes.prune_deleted(&*log).await
                }
            }
        })
        .map_err(ComposeError::AlreadyBound)?;
    // Start-up `recover` (`agent-rooms.ts:465-480`), started and not awaited (`session-host.ts:430-432`): its failure is logged, not the core's start's.
    // After the first load, rooms whose exchange a dead process left running are marked interrupted (flip-rooms-4) and the catalog
    // is republished (`agent-rooms.ts:479`), ahead of the mutations that awaited the same load (`ready::recover`). Those wait for it, so
    // its pass is bounded: one that does not end in time is the recovery's logged failure, and they go on.
    drop(easyhub_core_rooms::rooms::ready::recover(
        rooms.clone(),
        rooms_ready.clone(),
        {
            let (live, rooms, summaries) = (live_rooms.clone(), rooms.clone(), room_summaries.clone());
            move || async move {
                live.recover(&rooms).await?;
                easyhub_rt::time::timeout(ROOM_RECOVERY_REPUBLISH, summaries.republish_now()).await.map_err(|_| {
                    easyhub_core_rooms::rooms::RoomError::Port(format!(
                        "the catalog's republish after the rooms' first load did not end within {} s",
                        ROOM_RECOVERY_REPUBLISH.as_secs()
                    ))
                })
            }
        },
        room_log.clone(),
    ));
    // The core is the attached room host (`registerAgentRoomHost(host.agentRoomHost())`, desktop-service.ts:788).
    let room_host_registration = room_hosts.register_host(
        Arc::new(easyhub_core_rooms::rooms::room_relay::MemberRelay::new(rooms.clone(), room_calls.clone(), rooms_ready.clone())),
        // `member` / `ask`: a `session` send to a room log (agent-room-messages.ts `addressee`, `acceptAsk`).
        Some(Arc::new(easyhub_core_rooms::rooms::room_ask::RoomAsks::new(live_rooms.clone(), Arc::new(room_calls.clone()), rooms_ready.clone()))),
    );
    builder.register(Arc::new(easyhub_core_rooms::rooms::service::RoomService::new(
        rooms.clone(),
        room_host.clone(),
        room_runner.clone(),
        domain_inputs.scopes.scopes("room").map_err(ComposeError::ComposeDomains)?,
        definition_names.clone(),
        rooms_ready.clone(),
        // A user's message into a room (`room/send`, the composer's `submitToSession` on a room log).
        Arc::new(easyhub_core_rooms::rooms::user_send::UserSend::new(rooms.clone(), live_rooms.clone(), room_calls.clone())),
    )))?;
    // A room member's tool approval (wp-session-36) is wired through the ports above: `SessionRoomApprovals` is `RoomPorts.approvals` (`answer_member_approval`) and publishes the
    // decorated view (`RoomSummaries::publish_room`, `thread/roomView/updated`), `DirectoryRoomDaemon::read_snapshot` carries `member_approval` as the snapshot's `toolApproval`, and
    // `late_room_members` hands a resolved approval back to the rooms. A client answers the member's request as the response to its server request (P §8.3), not through a room method.
    // The workspaces (wp-session-32): the project registry is the concrete `WorkspaceService`; `ProjectConnectors` and the agent connector API share ONE
    // `ConnectorCatalog`; `SessionWorkspaces` is one value for the project service, the thread scm service, `ThreadSettingsParts` and the git tool.
    let project_registry: Arc<dyn easyhub_core_session::project::service::Registry> = workspace.clone();
    let connector_catalog: Arc<dyn easyhub_core_agents::agents::connector_api::ConnectorCatalog> =
        Arc::new(easyhub_core_agents::agents::connector_api::McpConnectors::new(mcp.mcp_domain.clone(), connector_policy.clone()));
    let project_connectors = easyhub_core_session::project::connectors::ProjectConnectors::new(
        project_registry.clone(),
        connector_catalog.clone(),
        &b.data_dir,
        easyhub_mcp::permissions::PolicyIo { maintenance: b.tokens.maintenance_io, interactive: b.tokens.interactive_io, durability: b.tokens.durability_io },
    );
    // The agent and project-connector setup actions (`setup-tool/agent-settings-actions.mjs`): the same connector catalog, grant store and project
    // switches the settings surfaces use; a connector tool's widening asks on the calling turn's approval gate (`GateWidenCards`).
    agent_settings_actions
        .bind(Arc::new(easyhub_core_agents::setup::AgentSettingsSetup::new(
            Arc::new(easyhub_core_agents::agents::AgentConnectors::new(mcp.agents.clone(), connector_catalog.clone())),
            Arc::new(easyhub_core_agents::agents::AgentPermissions::new(grants.clone())),
            Arc::new(project_connectors.clone()),
            Arc::new(easyhub_core_agents::setup::GateWidenCards),
            grants.clone(),
        )))
        .map_err(ComposeError::AlreadyBound)?;
    let worktree_setup = Arc::new(easyhub_core_session::session::worktree::worktree_setup::WorktreeSetup::new(worktrees.clone(), b.process_manager.clone()));
    // `SessionWorkspaceHost` needs the `HostRuntime`: the live one over the directory, the agent registry, the shells and the stores (flip-ce-misc rows).
    let host_runtime: Arc<dyn easyhub_core_session::session::worktree::worktree_host_impl::HostRuntime> =
        Arc::new(crate::host_runtime_draft::LiveHostRuntime {
            directory: directory.clone(),
            shells: b.shell_control.clone(),
            registry: agent_registry.clone(),
            callers: mcp.callers.clone(),
            reuses: path.reuses.clone(),
            read_state: read_state.clone(),
            durability: b.tokens.durability_io,
            prompt_reroot: easyhub_core_session::session::worktree::PromptReroot::new(directory.clone(), threads.clone())
                .with_surface(surface_generation.clone()),
            user_cwd: easyhub_core_session::session::UserCwd::new(b.data_dir.clone(), b.tokens.interactive_io),
            board: job_board.clone(),
            stored: easyhub_core_session::session::worktree::worktree_consumers::StoredConsumers::new(stored_sessions.clone()),
            core_memory: core_memory.clone(),
            prompt_io,
            probes: startup_probes.clone(),
            observed: startup_observed.clone(),
            facts: prompt_facts.clone(),
            instruction_files: Arc::new({
                let config = config.clone();
                move || prompt_config_slice(&config.full())["instructionFiles"].clone()
            }),
            config: config.clone(),
        });
    let workspaces = easyhub_core_session::session::worktree::SessionWorkspaces::new(
        worktrees.clone(),
        worktree_sessions.clone(),
        {
            let ids = live_ids.clone();
            Arc::new(move || ids().into_iter().collect())
        },
        Arc::new(easyhub_core_config::config::ConfigWorktreeSettings::new(config.clone())),
        Arc::new(easyhub_core_session::session::worktree::worktree_host_impl::SessionWorkspaceHost::new(
            directory.clone(),
            threads.clone(),
            host_runtime,
            worktree_setup.clone(),
        )),
        easyhub_core_session::session::worktree::AdmissionGate::new(),
    );
    late_workspaces.bind(Arc::new(workspaces.clone())).map_err(|_| ComposeError::AlreadyBound("session workspaces"))?;
    let resolver = Arc::new(crate::project_workspaces::SessionProjectWorkspaces::new(
        Arc::new(easyhub_core_session::session::thread_settings::WorkspaceFolders::new(workspace.clone(), session_lanes())),
        worktrees.clone(),
    ));
    // `project/directory` and `project/touch` take a managed worktree path as Node's `projectScope` does: the one resolver.
    workspace.set_managed_projects(resolver.clone());
    project_workspaces.bind(resolver).map_err(|_| ComposeError::AlreadyBound("project workspaces"))?;
    late_turn_admission.bind(Arc::new(workspaces.clone())).map_err(ComposeError::AlreadyBound)?;
    late_live_workspace.bind(Arc::new(workspaces.clone())).map_err(ComposeError::AlreadyBound)?;

    // ---- the agent tool (flip-agent-worlds chain, landed at 51e73b496): `assemble(AgentParts{..})`, after the session workspaces (`AgentParts.spawn_admission`) ----
    let default_cwd = startup_cwd.to_string_lossy().into_owned();
    let session_completions = Arc::new(easyhub_core_session::session::agent_registry::flow::SessionCompletions::new(directory.clone()));
    let assembled = easyhub_agent::agent_tool::assemble(easyhub_agent::agent_tool::AgentParts {
        board: job_board.clone(),
        clock: clock_agent.clone(),
        registry: agent_registry.clone(),
        sessions: agent_sessions.clone(),
        turn_sessions: session_turns.clone(),
        turns: Arc::new(worker_turns.clone()),
        reviews: Arc::new(easyhub_core_review::turn_review::seams::AgentTurnReviews::new(turn_review.clone())),
        events: Arc::new(easyhub_core::run_host::hooks::HookSubagentEvents::new(hook_bus.clone(), {
            // The session's folder and hook payload fields, as the compaction hooks read them; a session that is not loaded runs hooks in the startup folder with Node's defaults.
            let (late, startup_cwd) = (late.clone(), startup_cwd.clone());
            Arc::new(move |session: &str| match late.live_header(session) {
                Some(header) => (
                    header.get("cwd").and_then(|v| v.as_str()).filter(|c| !c.is_empty()).map_or_else(|| startup_cwd.clone(), std::path::PathBuf::from),
                    easyhub_core::run_host::compose_parts::common_of_header(&header),
                ),
                None => (startup_cwd.clone(), easyhub_mcp::hook_bus::HookCommon { permission_mode: Some("default".to_owned()), ..Default::default() }),
            })
        })),
        inbox: session_completions.clone(),
        owner_notify: session_completions.clone(),
        admission: agent_admission.clone(),
        starts: Arc::new(easyhub_core_session::session::agent_registry::flow::AgentTaskStarts::default()),
        workers: Arc::new(easyhub_core_session::session::agent_registry::workers::AgentWorkers::new(
            directory.clone(),
            threads.clone(),
            agent_registry.clone(),
            shell_jobs.clone(),
            clock.clone(),
        )),
        status_changed: {
            let activity = activity.clone();
            Arc::new(move || activity.everyone())
        },
        spawn_world: Arc::new(easyhub_core::run_host::agent_spawn_world::DirectorySpawnWorld {
            config: config.clone(),
            bots: route_bots.clone(),
            definitions: mcp.agents.clone(),
            registry: agent_registry.clone(),
            sessions: agent_sessions.clone(),
            directory: directory.clone(),
            providers: registry.clone(),
            agents: Some(Arc::new(crate::acp_tools::AgentAdmission(acp_agents.clone()))),
            windows: Arc::new(easyhub_core::run_host::agent_world::CatalogWindows(b.catalog.clone())),
            statusline: Arc::new(gateway_routes.clone()),
            runs: unattended.clone(),
        }),
        spawn_admission: Arc::new(workspaces.clone()),
        send_world: agent_send_world.clone(),
        terminal_trace: agent_registry.clone(),
        env: Arc::new(easyhub_core::run_host::agent_inputs::FileEnvironment::new(b.files.clone(), b.tokens.interactive_io, default_cwd.clone())),
        catalog: Some(Arc::new(easyhub_acp::routes::AgentModelCatalog {
            inner: Arc::new(easyhub_core::run_host::agent_board::ModelListCatalog {
                models: model_list.clone(),
                registry: registry.clone(),
                bots: route_bots.clone(),
                agent_state: Arc::new(|_| None),
            }),
            agents: acp_agents.clone(),
            settings: {
                let config = config.clone();
                Arc::new(move || config.agent().get("modelSettings").and_then(serde_json::Value::as_object).cloned().unwrap_or_default())
            },
        })),
        scopes: directory.clone(),
        errors: Arc::new(easyhub_agent::agent_tool::error_text::PlainErrorText),
        default_cwd,
        mcp_scope_id: None,
    });
    late_agent_port.bind(assembled.port()).map_err(|_| ComposeError::AlreadyBound("agent port"))?;
    late_worker_wakes.bind(Arc::new(assembled.send.clone())).map_err(|_| ComposeError::AlreadyBound("worker wakes"))?;
    let agent_runtime = assembled.runtime.clone();
    // The routine sessions of the channel stack (`LateRoutineSessions`): the spawn flow is the agents the executor runs.
    routine_sessions
        .bind(easyhub_core::run_host::routine_host::CoreRoutineSessions::new(
            directory.clone(),
            unattended.clone(),
            Arc::new(assembled.spawn.clone()),
            attachment_files.clone(),
            Arc::new(home_delivery.clone()),
        ))
        .map_err(|_| ComposeError::AlreadyBound("routine sessions"))?;
    builder.register(Arc::new(easyhub_core_session::project::service::ProjectService::new(
        project_registry.clone(),
        worktrees.clone(),
        workspaces.clone(),
        worktree_sessions.clone(),
        {
            let ids = live_ids.clone();
            Arc::new(move || ids().into_iter().collect())
        },
        project_connectors,
        domain_inputs.scopes.scopes("project").map_err(ComposeError::ComposeDomains)?,
    )))?;
    let thread_scm = Arc::new(easyhub_core_session::session::worktree::worktree_service::ThreadScmService::new(
        workspaces.clone(),
        turn_review.clone(),
        domain_inputs.scopes.scopes("git").map_err(ComposeError::ComposeDomains)?,
    ));
    // The directory's `thread/start` (draft worktree) and `thread/fork` (heir's Project) reach the workspace service and the Projects through this cell.
    let new_place_folders: Arc<dyn easyhub_core_session::session::thread_settings::ProjectFolders> =
        Arc::new(easyhub_core_session::session::thread_settings::WorkspaceFolders::new(workspace.clone(), session_lanes()));
    late_new_place
        .bind(Arc::new(easyhub_core_session::session::worktree::worktree_service::ScmNewThreadPlace::new(thread_scm.clone(), new_place_folders)))
        .map_err(ComposeError::AlreadyBound)?;
    builder.register(thread_scm)?;
    // `thread/list`: the room rows overlay the stored list (wp-session-32).
    // (`thread_list` itself is built above, before the room republish that reads it.)
    builder.register(thread_list.clone())?;
    // `model/list` (the same `ModelListService` the web-search rows call), with the ACP agents' entries after the catalog's while the feature is on and a CLI is ready.
    builder.register(Arc::new(easyhub_acp::routes::AgentModelList {
        inner: model_list.clone(),
        agents: acp_agents.clone(),
        settings: {
            let config = config.clone();
            Arc::new(move || config.agent().get("modelSettings").and_then(serde_json::Value::as_object).cloned().unwrap_or_default())
        },
    }))?;
    // wp-ai-admin `RouteService` (EffortTuning): the route cell, the adapter the cell's writer applies through (the one bound `late_route_session`), the live route writer
    // and the follow-the-thread route. `usage` is `ProviderUsageSources` (`StatuslineUsage`), whose api-key lookups need the api-key store and `ApiUsageService`.
    let usage_sources = easyhub_core_domains::domains::ai_account::usage::sources::ProviderUsageSources::new(
        oauth_usage.clone(),
        registry.clone(),
        account_store.clone(),
        Arc::new(easyhub_ai::service::api_usage::ApiUsageService::new(
            Arc::new(easyhub_ai::service::usage_ports::RoutedUsageHttp::following(http_send.clone())), // bare `fetch` follows redirects
            media_keys.clone(), // the registry's one `ApiKeyStore` (builder_env.keys), never a second one
            process.vault.clone(),
            process.env.clone(),
            credential_io,
            b.data_dir.clone(),
            now_ms.clone(),
        )),
    );
    // The boot's scheduleStatuslineUsageWarmup() (session.mjs:125): it prepares the live Main route's OAuth provider and refreshes its usage reading.
    statusline_warmup
        .bind(
            {
                let main = main_route.clone();
                Arc::new(move || main.route())
            },
            Arc::new(easyhub_core_domains::domains::ai_admin::statusline_warmup::ReadinessPrep {
                keychain: keychain_live.clone(),
                config: config.clone(),
                loaded: loaded_config.clone(),
                readiness: readiness.clone(),
            }),
            usage_sources.clone(),
            Arc::new(crate::prewarm_world::DaemonWarmupGates { liveness: liveness.clone(), directory: late.clone(), close_requested: close_requested.clone() }),
        )
        .map_err(|()| ComposeError::AlreadyBound("statusline usage warm-up"))?;
    warmup_schedulers.schedule_statusline_usage_warmup();
    let route_writer = Arc::new(easyhub_core_ports::ports::route_write::LiveRouteWriter {
        cell: routes.clone(),
        session: late_route_session.clone(),
        config: config.clone(),
        facts: provider_facts.clone(),
        usage: usage_sources.clone(),
    });
    let route_follow =
        Arc::new(easyhub_core_ports::ports::route::SessionRoutes::new(threads.clone(), threads.clone(), late_route_session.clone(), routes.clone()));
    // A `route/set` or `fast/set` with no thread acts on the pre-session route (`PRE_SESSION`): there is no session to follow, tune or switch, and
    // asking the directory for one opened the sessions folder itself as a session (`session-store-open: unexpected entry`).
    let route_session = Arc::new(easyhub_core_domains::domains::ai_admin::route_set_service::PreSessionAware { inner: route_follow.clone() });
    let route_service = Arc::new(easyhub_core_domains::domains::ai_admin::route_service::RouteService {
        config: config.clone(),
        facts: provider_facts.clone(),
        // Leaving an agent's route ends the agent's process; an agent's route has no provider usage to read.
        writer: Arc::new(easyhub_acp::routes::AgentRouteWriter { inner: route_writer, agents: acp_agents.clone() }),
        session: route_session,
        models: model_list.clone(),
        controls: directory.clone(),
    });
    // The route a `thread/start` thread begins on is the route service's, and so is the route a thread's runtime boots on (a session
    // created on its creator's route, a thread resumed from its record). Bound before the recoveries below are spawned: a thread they
    // open for use before the bind would keep the config's route instead of its record's.
    late_new_route.bind(route_service.clone()).map_err(|_| ComposeError::AlreadyBound("new thread route"))?;
    route_setup_actions
        .bind(Arc::new(easyhub_core_domains::domains::ai_admin::route_actions::RouteActions {
            writes: Arc::new(easyhub_core_domains::domains::ai_admin::route_actions::ServiceWrites {
                routes: route_service.clone(),
                agents: route_setter.clone(),
            }),
            sessions: Arc::new(easyhub_core_session::session::route_setup::SessionRouteSetup::new(directory.clone(), route_bots.clone(), route_setup_calls)),
            callers: mcp.callers.clone(),
            schema: easyhub_tools::orch::setup_input::input_schema(),
        }))
        .map_err(ComposeError::AlreadyBound)?;
    // The task-report host (`createAgentTaskSessions`): a bot's sends are watched durably in its home's queue, followed to the final answer and reported
    // there; the watches an earlier process left are re-attached at start. The same `BotWork` the list overlay reads; the `session` tool's send reports through it.
    {
        let pending_queue = easyhub_core::run_host::compose_parts::pending_rows(&directory, clock.clone()).queue;
        let report_host = easyhub_services::task_reports::host::TaskReportHost::new(
            Arc::new(home_delivery.clone()),
            Arc::new(easyhub_core::run_host::task_report_store::DirectoryReportSessions {
                directory: directory.clone(),
                queue: pending_queue.clone(),
                completions: session_completions.clone(),
                lane: b.tokens.durability_io,
                data_dir: b.data_dir.clone(),
                scopes: sensitive_scopes.clone(),
            }),
            Arc::new(easyhub_core::run_host::task_report_store::DaemonReportAgents {
                directory: directory.clone(),
                queue: pending_queue,
                board: job_board.clone(),
                pool: agent_pool.clone(),
                workers: agent_registry.clone(),
                now_ms: now_ms.clone(),
            }),
            bot_work.clone(),
            Arc::new(easyhub_services::bots::delivery::env::SleepRetry),
        );
        let process_token = uuid::Uuid::now_v7().to_string();
        let tasks = easyhub_services::task_reports::send::TaskSends::new(
            report_host.clone(),
            Arc::new(easyhub_core::run_host::tool_pool::session_send::DirectorySubmit(directory.clone())),
            process_token.clone(),
            now_ms.clone(),
        );
        late_attachments
            .bind(Arc::new(easyhub_core::run_host::tool_pool::session_attachments::HandoffAttachments {
                messages: directory.clone(),
                lane: b.tokens.durability_io,
                data_dir: b.data_dir.clone(),
                scopes: sensitive_scopes.clone(),
            }))
            .map_err(ComposeError::AlreadyBound)?;
        let (records, turns) = (agent_registry.clone(), directory.clone());
        late_send
            .bind(Arc::new(easyhub_core::run_host::tool_pool::session_send::SessionSend {
                directory: directory.clone(),
                tasks,
                chains: easyhub_core::run_host::tool_pool::session_send::CallerChains {
                    record: records,
                    turn: Arc::new(move |id: &str| {
                        let thread = easyhub_core_api::ids::ThreadId::from(id);
                        (turns.turn_hop(&thread), turns.turn_bot_chain(&thread))
                    }),
                },
                names: agent_names.clone(),
                catalog: Arc::new(easyhub_core::run_host::tool_pool::session_send::ModelListRows(model_list.clone())),
                effort: Arc::new(easyhub_core::run_host::tool_pool::session_send::RouteEffort(route_service.clone())),
                rebind: Arc::new(easyhub_core::run_host::tool_pool::session_send::SendWorldRebind(agent_send_world.clone())),
                create: Arc::new(easyhub_core::run_host::tool_pool::session_create::DirectoryCreate {
                    directory: directory.clone(),
                    projects: project_list.clone(),
                    config: config.clone(),
                    routes: route_context.clone(),
                    listing: late_listing.clone(),
                    data_dir: b.data_dir.clone(),
                    io: b.tokens.interactive_io,
                }),
                rooms: room_hosts.clone(),
                hop_limit: {
                    let config = config.clone();
                    Arc::new(move || config.bot_handoff_limit() as u32)
                },
            }))
            .map_err(ComposeError::AlreadyBound)?;
        late_bot_sources
            .bind(Arc::new(easyhub_core::run_host::tool_pool::session_bots::LiveBotSources {
                definitions: mcp.agents.clone(),
                config: config.clone(),
                delivery: home_delivery.clone(),
                held: {
                    let held = held_requests.clone();
                    Arc::new(move || held.pending().iter().filter_map(|row| serde_json::to_value(row).ok()).collect())
                },
                automation: channel_admin.clone(),
                overlay: list_overlay.clone(),
                data_dir: b.data_dir.clone(),
                io: b.tokens.interactive_io,
                now_ms: now_ms.clone(),
            }))
            .map_err(ComposeError::AlreadyBound)?;
        // `recoverScheduleResults()` (`daemon.mjs:1221`): the results an earlier process left queued are posted now.
        let queued_results = home_delivery.clone();
        drop(easyhub_rt::spawn("routine-results-recover", easyhub_rt::TaskClass::Work, async move {
            if let Err(error) = queued_results.recover().await {
                easyhub_rt::node_stderr!("routine results recovery failed: {error}");
            }
        }));
        // `recover()`: every reporting turn an earlier process watched, and every quiet turn of a bot's it owned, re-attached.
        drop(easyhub_rt::spawn("task-report-recover", easyhub_rt::TaskClass::Work, async move {
            easyhub_services::task_reports::rearm::recover_task_watches(report_host, &process_token).await;
        }));
    }
    // The control thread's empty Main route follows the config as Node's `adoptFullConfig` does (`syncEmptyMainRoute`).
    let control_route_sync = route_service.follow_config();
    // The pick a turn start applies is the follow's (`SessionRoutes::apply_pending`).
    late_pending_route.bind(route_follow).map_err(|_| ComposeError::AlreadyBound("pending route"))?;
    chat_routes
        .bind(Arc::new(easyhub_core_domains::domains::ai_admin::chat_routes::ChatRoutes::new(route_service.clone())))
        .map_err(|_| ComposeError::AlreadyBound("agent chat routes"))?;
    // The archive and restore of a session with its sub-agent sessions: the user's (`thread/archive`) and the session auto-retention's.
    let archive_trees = Arc::new(easyhub_core_session::session::archive_trees::ArchiveTrees::new(
        directory.clone(),
        Arc::new(catalog_index.clone()),
        b.sections.clone(),
        worktree_maintenance.clone(),
        archive_stamps.clone(),
    ));
    let settings_service =
        Arc::new(easyhub_core_session::session::thread_settings::ThreadSettings::new(easyhub_core_session::session::thread_settings::ThreadSettingsParts {
            directory: directory.clone(),
            workspaces: workspaces.clone(),
            effort: route_service.clone(), // `impl EffortTuning for RouteService`; the same Arc as `RouteSetService.routes` and `ThreadRouteService`
            projects: Arc::new(easyhub_core_session::session::thread_settings::WorkspaceFolders::new(workspace.clone(), session_lanes())),
            trees: archive_trees.clone(),
            ops: domain_inputs.scopes.scopes("thread").map_err(ComposeError::ComposeDomains)?,
            surface: surface_generation.clone(),
            rows: rows_published.clone(),
        }));
    // The `session` tool's thread requests: the settings service answers its methods (`thread/setCwd`, the sidebar's), the directory the rest.
    late_requests
        .bind(Arc::new(easyhub_core::run_host::tool_pool::session_port::SettingsRequests::new(directory.clone(), settings_service.clone())))
        .map_err(ComposeError::AlreadyBound)?;
    builder.register(settings_service)?;
    // `thread/setWorkflow`, `thread/setOrchestrationMode`, `thread/setOutputStyle`, `thread/switchContext` (`compose-seams.md` "wu-thread-settings", landing wu-thread-settings-3; flip-brief A16): the context switch
    // closes the thread being left as `deleteSession` does and moves the surface generation with the gauge (`GaugeTarget`, Node's `invalidateContextStatusCache` + `invalidatePreSessionToolSurface`).
    let thread_settings = Arc::new(easyhub_core_config::workflow::thread_settings::ThreadSettings {
        workflow: workflow_config.clone(),
        styles: output_styles.clone(),
        switches: session_switches.clone(),
        context: Arc::new(easyhub_core_session::session::thread_switches::SessionContextSwitch::new(
            directory.clone(),
            session_close.clone(),
            Arc::new(easyhub_core_session::session::thread_switches::GaugeTarget(gauge.clone(), surface_generation.clone())),
        )),
        ops: domain_inputs.scopes.scopes("thread").map_err(ComposeError::ComposeDomains)?,
    });
    // A new task's draft workflow and mode are these methods of the new thread (`configureDraft` → `invokeSession`).
    late_draft_settings.bind(thread_settings.clone()).map_err(|_| ComposeError::AlreadyBound("draft settings"))?;
    builder.register(thread_settings)?;
    // `thread/contextStatus` (`ThreadContextService`) over the same world; `thread/backgroundTerminals/*`, `thread/listShellJobs`, `thread/listStoppableShellJobs`
    // (`ShellJobsService`) over the one `SessionThreads`, the shell control and a git sight on the maintenance lane; both share the one `thread` op scope (in `OP_SCOPES`).
    builder.register(Arc::new(easyhub_core_session::session::thread_context::ThreadContextService::new(Arc::new(
        easyhub_core_session::session::thread_context::LiveContextStatus::new(context_world.clone()),
    ))))?;
    builder.register(Arc::new(easyhub_core_session::session::shell_jobs::ShellJobsService::new(
        b.shell_control.clone(),
        threads.clone(),
        Arc::new(easyhub_core_session::session::workspace_sight::GitSight::new(b.tokens.maintenance_io)),
        domain_inputs.scopes.scopes("thread").map_err(ComposeError::ComposeDomains)?,
    )))?;
    // `thread/turnActions/*` and `thread/resizeImage`: the directory, the agent runtime of `assemble(AgentParts{..})` (wp-agent), the ext-host image codec, the `thread` scope.
    builder.register(Arc::new(easyhub_core_session::session::turn_actions::TurnActionsService::new(
        directory.clone(),
        agent_runtime,
        Arc::new(easyhub_exthost::ExtImageCodec::new(b.ext_host.clone())),
        domain_inputs.scopes.scopes("thread").map_err(ComposeError::ComposeDomains)?,
    )))?;
    // `thread/imageRecovery`: the local fixes of an image refusal and the state of the restore check, over the directory and the
    // data directory the conversation's image choices are kept in.
    builder.register(Arc::new(easyhub_core_session::session::image_recovery_service::ImageRecoveryService::new(
        directory.clone(),
        b.data_dir.clone(),
        domain_inputs.scopes.scopes("thread").map_err(ComposeError::ComposeDomains)?,
    )))?;
    // `config/getSettingsSnapshot`, `thread/setProgressHint`, `thread/restoreOlderTranscript`, `thread/restoreNewerTranscript` (the terminal client's calls; `thread/rememberPromptHistory` is the thread actor's):
    // the snapshot reads go through the late domain table the setup status readers use and the web-search route through the workflow config; the hint is the runtime section's.
    let web_route = workflow_config.clone();
    let snapshot_reads = easyhub_core_session::session::tui_client_methods::SettingsReads::new(pre_late.clone(), move || web_route.web_search_route());
    builder.register(easyhub_core_session::session::tui_client_methods::TuiClientService::new(
        snapshot_reads,
        Arc::new(easyhub_core::run_host::compose_parts::LateThreads(late.clone())),
    ))?;
    (
        composed,
        builder,
        workspace,
        phone_grants,
        live_view_slot,
        scm_service,
        pc_helper,
        pc_access,
        late_room_summaries,
        rooms,
        archive_stamps,
        room_sessions,
        maintainer,
        room_log,
        room_approvals,
        live_rooms,
        room_calls,
        room_runner,
        bot_summaries,
        bot_work,
        list_overlay,
        catalog_handle,
        thread_list,
        heartbeat,
        room_summaries,
        room_host,
        rows_published,
        rooms_ready,
        home_rooms,
        room_host_registration,
        project_registry,
        connector_catalog,
        worktree_setup,
        workspaces,
        session_completions,
        assembled,
        usage_sources,
        route_service,
        control_route_sync,
        archive_trees,
    )
}
