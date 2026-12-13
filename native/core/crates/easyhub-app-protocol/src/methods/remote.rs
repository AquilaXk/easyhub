//! Connections, remote hosts, remote access, PC access, and profile migration client methods.

macro_rules! rows {
    ($cb:ident ! (@acc { $($acc:tt)* } $rest:tt)) => {
        $cb!(@acc {
            $($acc)*
            /// Subscribe the `connections` scoped feed; with `connectionId` only that server's `link/<id>` and `ports/<id>` are delivered. Caller: M or S.
            ConnectionsSubscribe => "connections/subscribe" {
                params: ConnectionsSubscribeParams,
                result: v2::feed::Subscription,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// End a `connections/subscribe` subscription. Caller: M or S.
            ConnectionsUnsubscribe => "connections/unsubscribe" {
                params: ConnectionsUnsubscribeParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The saved SSH servers (the desktop's `sshListHosts`). Caller: M.
            ConnectionsSshList => "connections/ssh/list" {
                params: ConnectionsNoParams,
                result: Vec<SshHost>,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Local name of a saved SSH server (`sshRenameHost`). Caller: M.
            ConnectionsSshRename => "connections/ssh/rename" {
                params: ConnectionsRenameParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Forget a saved server: its pins and generated config on this PC, then the entry; what was removed comes back (`sshForgetHost`). Caller: M.
            ConnectionsSshForget => "connections/ssh/forget" {
                params: ConnectionsIdParams,
                result: SshForgetResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Open (or focus) a saved server's window; a failure comes back as a result (`sshOpenHost`). Caller: M.
            ConnectionsSshOpen => "connections/ssh/open" {
                params: ConnectionsIdParams,
                result: SshConnectResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Host aliases of this PC's `~/.ssh/config`, wildcard patterns skipped (`sshConfigHosts`). Caller: M.
            ConnectionsSshConfigHosts => "connections/ssh/configHosts" {
                params: ConnectionsNoParams,
                result: Vec<SshConfigHost>,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Read the server's host key, compare it with this PC's known_hosts and open an attempt bound to the caller (`sshInspectHostKey`). Caller: M.
            ConnectionsSshInspect => "connections/ssh/inspect" {
                params: SshInspectParams,
                result: SshInspection,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Connect the inspected address, save the server and open its window; progress arrives as `connections/ssh/progress` (`sshConnect`). Caller: M, the caller that minted attemptId.
            ConnectionsSshConnect => "connections/ssh/connect" {
                params: SshConnectParams,
                result: SshConnectResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Cancel a connect attempt (`sshCancel`). Caller: M, the caller that minted attemptId.
            ConnectionsSshCancel => "connections/ssh/cancel" {
                params: SshCancelParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Answer a question ssh asked; `secret: null` cancels it (`sshAskpassReply`). Caller: M, the caller that minted attemptId.
            ConnectionsSshAskpassReply => "connections/ssh/askpassReply" {
                params: SshAskpassReplyParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Remove EasyHub from a saved server over ssh, then optionally forget the entry (`sshCleanupHost`). Caller: M.
            ConnectionsSshCleanup => "connections/ssh/cleanup" {
                params: SshCleanupParams,
                result: SshCleanupResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Per-server settings: folder, login key file, auto-reconnect, model login, providers, grace (`sshUpdateHostSettings`). Caller: M.
            ConnectionsSshUpdateSettings => "connections/ssh/updateSettings" {
                params: SshUpdateSettingsParams,
                result: SshHost,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The connection log of a server (`sshDiagnosticsLog`). Caller: M or S.
            ConnectionsSshDiagnosticsLog => "connections/ssh/diagnosticsLog" {
                params: SshDiagnosticsRefParams,
                result: SshLogView,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The text to copy for a bug report (`sshDiagnosticsCopy`). Caller: M or S.
            ConnectionsSshDiagnosticsCopy => "connections/ssh/diagnosticsCopy" {
                params: SshDiagnosticsRefParams,
                result: SshDiagnosticsText,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The last 200 lines of the server's daemon.log (`sshServerLog`). Caller: M or S.
            ConnectionsSshServerLog => "connections/ssh/serverLog" {
                params: SshDiagnosticsRefParams,
                result: SshServerLog,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The provider logins stored on a saved server (`sshServerLogins`). Caller: M.
            ConnectionsSshServerLogins => "connections/ssh/serverLogins" {
                params: ConnectionsIdParams,
                result: SshServerLogins,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Start a subscription login on the server; the flow carries `openUrl` for the renderer's `openExternal` (`sshServerLoginBegin`). Caller: M.
            ConnectionsSshServerLoginBegin => "connections/ssh/serverLoginBegin" {
                params: SshServerLoginProviderParams,
                result: SshServerLoginFlow,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// State of a server login flow (`sshServerLoginStatus`). Caller: M.
            ConnectionsSshServerLoginStatus => "connections/ssh/serverLoginStatus" {
                params: SshServerLoginFlowParams,
                result: SshServerLoginFlow,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Complete a pending login with the address the browser was redirected to (`sshServerLoginComplete`). Caller: M.
            ConnectionsSshServerLoginComplete => "connections/ssh/serverLoginComplete" {
                params: SshServerLoginCompleteParams,
                result: SshServerLoginFlow,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Cancel a server login flow (`sshServerLoginCancel`). Caller: M.
            ConnectionsSshServerLoginCancel => "connections/ssh/serverLoginCancel" {
                params: SshServerLoginFlowParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Store an API key on the server (`sshServerLoginSaveKey`). Caller: M.
            ConnectionsSshServerLoginSaveKey => "connections/ssh/serverLoginSaveKey" {
                params: SshServerLoginSaveKeyParams,
                result: SshServerLogins,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Remove a provider login from the server (`sshServerLoginLogout`). Caller: M.
            ConnectionsSshServerLoginLogout => "connections/ssh/serverLoginLogout" {
                params: SshServerLoginProviderParams,
                result: SshServerLogins,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Delete a custom provider and its models from the server (`sshServerLoginRemoveCustom`). Caller: M.
            ConnectionsSshServerLoginRemoveCustom => "connections/ssh/serverLoginRemoveCustom" {
                params: SshServerLoginProviderParams,
                result: SshServerLogins,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Open a server window for `EASYHUB_SSH_TARGET` that is not remembered; the desktop host's own call. Caller: H.
            ConnectionsSshOpenEphemeral => "connections/ssh/openEphemeral" {
                params: SshOpenEphemeralParams,
                result: SshConnectResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// A server window's link to its daemon as last pushed (`getConnectionLink`). Caller: M or S.
            ConnectionsLinkGet => "connections/link/get" {
                params: ConnectionIdParams,
                result: Option<ConnectionLinkView>,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Reconnect now; a stopped connection is opened again (`retryConnection`). Caller: M or S.
            ConnectionsLinkRetry => "connections/link/retry" {
                params: ConnectionIdParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Run the waiting reconnect attempt now instead of after its countdown (`retryConnectionNow`). Caller: M or S.
            ConnectionsLinkRetryNow => "connections/link/retryNow" {
                params: ConnectionIdParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// A server window needs the user's connect attempt: the core focuses the main window and sends `connections/signIn`. Caller: S.
            ConnectionsLinkRequestSignIn => "connections/link/requestSignIn" {
                params: ConnectionIdParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// A server window's Ports panel as last pushed (`listServerPorts`). Caller: M or S.
            ConnectionsPortsList => "connections/ports/list" {
                params: ConnectionIdParams,
                result: ServerPortsView,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Forward a server port to 127.0.0.1 on this PC (`forwardServerPort`). An error message leads with port-invalid, port-privileged, port-busy, port-not-active or window-closed. Caller: S.
            ConnectionsPortsForward => "connections/ports/forward" {
                params: PortsForwardParams,
                result: PortForward,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Stop a port forward (`stopServerPortForward`). Caller: S.
            ConnectionsPortsStop => "connections/ports/stop" {
                params: PortsStopParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Dismiss a suggested port (`dismissServerPort`). Caller: S.
            ConnectionsPortsDismiss => "connections/ports/dismiss" {
                params: PortsDismissParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// "Reopen server windows when the app starts" (`getReopenServerWindows`). Caller: M.
            ConnectionsRestoreGet => "connections/restore/get" {
                params: ConnectionsNoParams,
                result: ConnectionsRestoreState,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Set "Reopen server windows when the app starts" (`setReopenServerWindows`). Caller: M.
            ConnectionsRestoreSet => "connections/restore/set" {
                params: ConnectionsRestoreState,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The reopenings still running or failed (`getServerRestoreProgress`). Caller: M.
            ConnectionsRestoreProgress => "connections/restore/progress" {
                params: ConnectionsNoParams,
                result: Vec<ServerRestoreProgress>,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Where a server window's relay dials the tunnel: its url, token and server instance id. The server token reaches the host. Caller: H.
            ConnectionsEndpoint => "connections/endpoint" {
                params: ConnectionIdParams,
                result: ConnectionEndpoint,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The saved "Connect to another PC" hosts, `open: false` (the desktop fills it) (`listRemoteHosts`). Caller: H or M.
            RemoteHostsList => "remoteHosts/list" {
                params: ConnectionsNoParams,
                result: Vec<RemoteHost>,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Redeem the main PC's 6-digit code and save that host (`connectRemoteHostByCode`). Caller: H.
            RemoteHostsRedeemCode => "remoteHosts/redeemCode" {
                params: RemoteHostRedeemParams,
                result: RemoteHostRedeemed,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Local name of a saved remote PC (`renameRemoteHost`). Caller: H.
            RemoteHostsRename => "remoteHosts/rename" {
                params: ConnectionsRenameParams,
                result: RemoteHost,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Forget a saved remote PC and clear its stored pairing (`forgetRemoteHost`). Caller: H.
            RemoteHostsForget => "remoteHosts/forget" {
                params: ConnectionsIdParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// A window for a saved remote PC finished loading: its last-connected time is now (`remote-host-windows.ts` touch). An id no longer saved changes nothing. Caller: H.
            RemoteHostsTouch => "remoteHosts/touch" {
                params: ConnectionsIdParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Which of the saved hosts' desktops are connected to their relay right now. Caller: H.
            RemoteHostsPresence => "remoteHosts/presence" {
                params: RemoteHostPresenceParams,
                result: RemoteHostPresenceResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Enable remote access.
            RemoteAccessSetEnabled => "remoteAccess/setEnabled" {
                params: RemoteAccessSetEnabledParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh],
            },
            /// Desktop name.
            RemoteAccessSetName => "remoteAccess/setName" {
                params: RemoteAccessSetNameParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh],
            },
            /// Device alias.
            RemoteAccessSetClientAlias => "remoteAccess/setClientAlias" {
                params: RemoteAccessSetClientAliasParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh],
            },
            /// Rotate the pairing identity.
            RemoteAccessRotate => "remoteAccess/rotate" {
                params: RemoteAccessRotateParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh],
            },
            /// Approve or deny a pairing claim.
            RemoteAccessResolveClaim => "remoteAccess/resolveClaim" {
                params: RemoteAccessResolveClaimParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh],
            },
            /// Request a pairing code.
            RemoteAccessPairCode => "remoteAccess/pairCode" {
                params: RemoteAccessPairCodeParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh],
            },
            /// Revoke a device.
            RemoteAccessRevokeClient => "remoteAccess/revokeClient" {
                params: RemoteAccessRevokeClientParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh],
            },
            /// Settle owed controller keys.
            RemoteAccessSettleOwedControllerKeys => "remoteAccess/settleOwedControllerKeys" {
                params: RemoteAccessSettleOwedControllerKeysParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh],
            },
            /// Deliver a screen controller key.
            RemoteAccessDeliverScreenControllerKey => "remoteAccess/deliverScreenControllerKey" {
                params: RemoteAccessDeliverScreenControllerKeyParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh, Relay],
            },
            /// Relay Web Push public key.
            RemoteAccessPushPublicKey => "remoteAccess/pushPublicKey" {
                params: RemoteAccessPushPublicKeyParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Register a Web Push subscription.
            RemoteAccessRegisterPushSubscription => "remoteAccess/registerPushSubscription" {
                params: RemoteAccessRegisterPushSubscriptionParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh, Relay],
            },
            /// Remove a Web Push subscription.
            RemoteAccessRemovePushSubscription => "remoteAccess/removePushSubscription" {
                params: RemoteAccessRemovePushSubscriptionParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh, Relay],
            },
            /// Register native push.
            RemoteAccessRegisterNativePush => "remoteAccess/registerNativePush" {
                params: RemoteAccessRegisterNativePushParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh, Relay],
            },
            /// Remove native push.
            RemoteAccessRemoveNativePush => "remoteAccess/removeNativePush" {
                params: RemoteAccessRemoveNativePushParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh, Relay],
            },
            /// Activate remote access, an explicit user action (Node `remote.start(true)`), and answer the full `remote` section value as it stands afterwards.
            RemoteAccessActivate => "remoteAccess/activate" {
                params: RemoteAccessActivateParams,
                result: JsonValue,
                scope: global("remoteAccess"),
                class: C2,
                mutation: op(RemoteAccess),
                origins: [Local, Ssh],
            },
            /// The full `remote` section value: the list method of the section when it is published as a stub.
            RemoteAccessState => "remoteAccess/state" {
                params: RemoteAccessStateParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// PC access readiness: the secure-desktop service install state, the paired phones' keys it holds or lacks, and the revocations owed (Node's `PcAccess.readiness`, pc-access.ts). Local only.
            PcAccessReadiness => "pcAccess/readiness" {
                params: v2::pc_access::PcAccessReadinessParams,
                result: v2::pc_access::PcAccessReadiness,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// PC access Approve: one UAC install-or-enroll of every paired phone's key, applying the owed revocations in the same call (Node's `PcAccess.approve`, pc-access.ts). Local only.
            PcAccessApprove => "pcAccess/approve" {
                params: v2::pc_access::PcAccessApproveParams,
                result: v2::pc_access::PcAccessApproval,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The desktop-profile move's state: its generation, and the profile directory the core has recorded (Local only).
            MigrateProfileStatus => "migrate/profile/status" {
                params: v2::migrate_profile::MigrateProfileStatusParams,
                result: v2::migrate_profile::MigrateProfileStatus,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Adopts the Electron profile for a core started without it: moves the profile files of generation 2 into the data dir (idempotent; only the profile recorded already may be named again). Local only.
            MigrateProfileAdopt => "migrate/profile/adopt" {
                params: v2::migrate_profile::MigrateProfileAdoptParams,
                result: v2::migrate_profile::MigrateProfileAdopted,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
        } $rest);
    };
}

pub(super) use rows;
