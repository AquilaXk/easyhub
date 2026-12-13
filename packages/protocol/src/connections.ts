// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { SubscriptionId } from "./common.ts";

/**
 * `connections/endpoint`: where a server window's relay dials the tunnel.
 */
export type ConnectionEndpoint = { url: string, token: string, serverInstanceId: string, };

/**
 * A connection (`local` or a saved server's id): `link/get`, `link/retry`, `link/retryNow`, `link/requestSignIn`,
 * `ports/list`, `endpoint`.
 */
export type ConnectionIdParams = { connectionId: string, };

export type ConnectionKind = "desktop" | "tui" | "cli" | "remoteDesktop" | "phone" | "channelBridge";

/**
 * What the window shows while the tunnel is up, recovering, lost or paused for sleep.
 */
export type ConnectionLinkState = { "status": "connected" } | { "status": "reconnecting", attempt: number,
/**
 * Epoch ms; `null` while an attempt is running.
 */
nextRetryAt: number | null, } | { "status": "lost", terminal: boolean, code: string, message: string, settingsRequired?: boolean, } | { "status": "paused" };

export type ConnectionLinkView = { connectionId: string, state: ConnectionLinkState,
/**
 * Last health round trip through the tunnel in ms; `null` before the first.
 */
rttMs: number | null,
/**
 * `false` when the server cannot run terminals; everything else still works.
 */
terminalsAvailable: boolean,
/**
 * Whose provider logins the server's models run on: `server` shows the "Server account" badge beside the model name.
 */
modelLogin: SshModelLogin, };

/**
 * What the core tells a server window once it is attached again.
 */
export type ConnectionNotice = { "kind": "reattached", finished: Array<string>, continued: Array<string>, interruptedModelCalls: number, } | { "kind": "outcome-unknown", sessionId: string, toolIds: Array<string>, } | { "kind": "model-sign-in", provider: string, };

/**
 * A saved server or a saved remote PC by its id (`ssh/forget`, `ssh/open`, `ssh/serverLogins`, `remoteHosts/forget`).
 */
export type ConnectionsIdParams = { id: string, };

/**
 * Params of a method that takes nothing.
 */
export type ConnectionsNoParams = Record<string, never>;

/**
 * `connections/notice`: to every subscriber of that connection.
 */
export type ConnectionsNoticeParams = { connectionId: string, notice: ConnectionNotice, };

/**
 * `connections/ssh/rename`, `remoteHosts/rename`.
 */
export type ConnectionsRenameParams = { id: string, name: string, };

/**
 * `connections/restore/get` result and `connections/restore/set` params: "Reopen server windows when the app starts".
 */
export type ConnectionsRestoreState = { enabled: boolean, };

/**
 * `connections/signIn`, to this PC's window: a server window needs the user's connect attempt (sign in again, or confirm a
 * changed host key).
 */
export type ConnectionsSignInParams = { id: string, name: string, target: string, };

/**
 * `connections/subscribe`: with `connectionId` only `link/<id>` and `ports/<id>` are delivered.
 */
export type ConnectionsSubscribeParams = { connectionId?: string, };

export type ConnectionsUnsubscribeParams = { subscriptionId: SubscriptionId, };

/**
 * Where the desktop keeps what the core launches: `host/claim` `resources`. The core reads them after the environment
 * variables `EASYHUB_SERVER_CORES_DIR` and `EASYHUB_ASKPASS_HELPER`.
 */
export type HostClaimResources = {
/**
 * The server cores a connection installs on a server.
 */
serverCoresDir?: string,
/**
 * The `easyhub-askpass` binary ssh runs as `SSH_ASKPASS`.
 */
askpassHelper?: string, };

/**
 * `host/window/close`.
 */
export type HostWindowCloseParams = { connectionId: string, };

/**
 * `host/window/closed`, host to core: a window the core asked for is gone; `byUser` unless the app is quitting.
 */
export type HostWindowClosedParams = { connectionId: string, byUser: boolean, windowToken?: string, };

/**
 * `host/window/focus`; `connectionId` `local` is the main window.
 */
export type HostWindowFocusParams = { connectionId: string, sessionId?: string, };

export type HostWindowKind = "ssh";

/**
 * `host/window/open`: opens (or focuses) the window of a server.
 */
export type HostWindowOpenParams = { connectionId: string, kind: HostWindowKind, name: string, windowToken?: string, };

export type HostWindowOpenResult = { opened: boolean, created?: boolean, };

/**
 * A server port forwarded to `127.0.0.1:<localPort>` on this PC.
 */
export type PortForward = { remotePort: number,
/**
 * 0 until the first local port is chosen.
 */
localPort: number, status: PortForwardStatus,
/**
 * Why it stopped, for `error`.
 */
message?: string, notice?: SshMessage, };

export type PortForwardStatus = "starting" | "active" | "error";

/**
 * `connections/ports/dismiss`.
 */
export type PortsDismissParams = { connectionId: string, port: number, };

/**
 * `connections/ports/forward`; `localPort: null` picks the same number when free.
 */
export type PortsForwardParams = { connectionId: string, remotePort: number, localPort: number | null, };

/**
 * `connections/ports/stop`.
 */
export type PortsStopParams = { connectionId: string, remotePort: number, };

/**
 * A saved "Connect to another PC" host on this machine.
 */
export type RemoteHost = { id: string, name: string,
/**
 * The host's pairing link: the relay origin plus its device route.
 */
url: string, addedAt: number, lastConnectedAt: number | null,
/**
 * Whether its window is open right now (the core answers `false`; the desktop fills it).
 */
open: boolean,
/**
 * Whether the host's desktop is connected to its relay right now. Absent when the relay could not be asked.
 */
online?: boolean, };

export type RemoteHostPresenceParams = { ids: Array<string>, };

export type RemoteHostPresenceResult = { online: Array<string>,
/**
 * Hosts the relay reported offline. A host in neither list could not be asked (its relay did not answer): its state is unknown.
 */
offline: Array<string>, };

export type RemoteHostRedeemParams = { code: string, };

/**
 * The answer to `remoteHosts/redeemCode`: the saved host and the one-time proof the relay redeemed the code (it rides the
 * first claim of the host's page; it is never stored and never in a list).
 */
export type RemoteHostRedeemed = { ticket: string, id: string, name: string,
/**
 * The host's pairing link: the relay origin plus its device route.
 */
url: string, addedAt: number, lastConnectedAt: number | null,
/**
 * Whether its window is open right now (the core answers `false`; the desktop fills it).
 */
open: boolean,
/**
 * Whether the host's desktop is connected to its relay right now. Absent when the relay could not be asked.
 */
online?: boolean, };

/**
 * One port something listens on, on the server.
 */
export type ServerPort = { port: number,
/**
 * Where it listens: `0.0.0.0`, `127.0.0.1`, `::`, `::1` (several, joined).
 */
addresses: Array<string>,
/**
 * The owning process, when the server lets the daemon read it.
 */
process?: string, pid?: number, };

export type ServerPortsView = {
/**
 * `null`: the last scan failed (see `scanError`) or none ran yet.
 */
detected: Array<ServerPort> | null, scanError?: string, forwards: Array<PortForward>,
/**
 * Ports that started listening after the panel first looked: offered for forwarding, never forwarded on their own.
 */
suggested: Array<number>, };

export type ServerRestorePhase = "connect" | "check" | "install" | "start" | "ready" | "failed";

/**
 * Startup reopening of the server windows open at the last quit, shown in this PC's window.
 */
export type ServerRestoreProgress = { id: string, name: string, phase: ServerRestorePhase, message?: string, };

export type SshAgentState = "running" | "empty" | "stopped" | "disabled" | "missing" | "unknown";

/**
 * State of the ssh-agent on this PC, for the login guidance.
 */
export type SshAgentStatus = { state: SshAgentState,
/**
 * Commands that bring the agent up and load a key, when there is something to run.
 */
command?: string, };

/**
 * A question from ssh (passphrase, password, one-time code) for the user; `close` withdraws it.
 */
export type SshAskpass = {
/**
 * The connect attempt or cleanup the question belongs to.
 */
attemptId: string, requestId: string, kind: SshAskpassKind,
/**
 * The server the question comes from, shown above text the server supplied.
 */
host?: string,
/**
 * The prompt exactly as ssh printed it.
 */
prompt: string,
/**
 * The previous answer was refused.
 */
retry: boolean, timeoutMs: number, };

export type SshAskpassKind = "passphrase" | "password" | "otp" | "other" | "close";

/**
 * `connections/ssh/askpassReply`; `secret: null` cancels the question. At most 4096 characters.
 */
export type SshAskpassReplyParams = { attemptId: string, requestId: string, secret: string | null, };

/**
 * `connections/ssh/cancel`.
 */
export type SshCancelParams = { attemptId: string, };

/**
 * `{ ok: true, hosts, detail?, forget? }` of a cleanup.
 */
export type SshCleanupDone = { ok: true, hosts: Array<SshHost>, detail?: string, detailNotice?: SshMessage,
/**
 * Present when the request asked to forget the server: how that went on this PC.
 */
forget?: SshLocalForget, };

export type SshCleanupParams = {
/**
 * The saved server to clean up; empty when `target` names a server that was never saved.
 */
id: string,
/**
 * A server that is not saved (a first connection that failed): the `user@host[:port]` the connect dialog was given. Used when
 * `id` is empty; the request's `forget` is then meaningless and ignored.
 */
target?: string | null, request: SshCleanupRequest, };

export type SshCleanupPhase = "connect" | "stop" | "remove" | "done";

/**
 * `connections/ssh/cleanupProgress`: the progress with the saved server it is for.
 */
export type SshCleanupProgressParams = { id: string, operationId: string, phase: SshCleanupPhase, detail?: string, detailNotice?: SshMessage, };

export type SshCleanupRequest = {
/**
 * The window's own id for this run; its questions arrive with it as `attemptId`.
 */
operationId: string,
/**
 * Also delete the server's work history.
 */
removeUserData: boolean,
/**
 * Forget the saved entry afterwards.
 */
forget: boolean, };

export type SshCleanupResult = SshCleanupDone | SshFailed;

/**
 * A `Host` alias of this PC's `~/.ssh/config`; `detail` is `user@host[:port]`.
 */
export type SshConfigHost = { alias: string, detail: string, };

/**
 * What `ssh -G` resolves the address to.
 */
export type SshConfigSummary = { hostName: string, user: string | null, port: number, proxyJump: string | null,
/**
 * A ProxyCommand is configured (its text is not shown).
 */
proxyCommand: boolean,
/**
 * Only when EasyHub could not set them aside: the Local/Remote/DynamicForward lines of the user's ssh config that apply while connected.
 */
forwards?: Array<string>, };

/**
 * `{ ok: true, host }` of a connect.
 */
export type SshConnectOk = { ok: true, host: SshHost, };

export type SshConnectParams = { attemptId: string, request: SshConnectRequest, };

export type SshConnectRequest = {
/**
 * From `connections/ssh/inspect`; also pairs the progress notifications with this call.
 */
attemptId: string,
/**
 * The user confirmed the fingerprint the inspection reported: save that key first.
 */
trustHostKey?: boolean,
/**
 * Replace the changed key: the server name typed to confirm (must equal the name `check.host` showed).
 */
replaceHostKey?: string,
/**
 * The user accepted the forwards listed in the inspection summary.
 */
acceptForwards?: boolean,
/**
 * Entered in the connect dialog's advanced options: used for this attempt and saved with the server.
 */
settings?: SshConnectSettings,
/**
 * Stop whatever daemon runs on the server and start this app's (after the user confirmed).
 */
forceRestart?: boolean, };

export type SshConnectResult = SshConnectOk | SshFailed;

/**
 * The settings a connect dialog's advanced options carry (`Pick<SshHostSettings, 'identityFile' | 'remoteCwd'>`).
 */
export type SshConnectSettings = { identityFile?: string, remoteCwd?: string, };

/**
 * Where an API key's effective value comes from on the server: its OS keychain, its private secrets file (no keychain
 * provider), or an environment variable (which wins over both).
 */
export type SshCredentialSource = "keychain" | "private-file" | "environment";

/**
 * `connections/ssh/diagnosticsLog`, `diagnosticsCopy`, `serverLog`: `ref` is a saved server's id or an address; a server
 * window always gets its own server.
 */
export type SshDiagnosticsRefParams = { ref: string, };

/**
 * The text to copy for a bug report (`connections/ssh/diagnosticsCopy`).
 */
export type SshDiagnosticsText = { text: string, };

/**
 * `{ ok: false, failure }` of a connect or a cleanup.
 */
export type SshFailed = { ok: false, failure: SshFailure, };

/**
 * A failure with the code behind its view.
 */
export type SshFailure = {
/**
 * The words of the failure by code, in the interface language; the kind's `message` is their English fallback.
 */
notice?: SshMessage,
/**
 * The error code behind the view (a bootstrap code such as `install-failed`, or the view's own name); shown in the details line.
 */
code?: string, } & ({ "kind": "host-key-changed", previous?: string, current?: string, } | { "kind": "host-key-revoked" } | { "kind": "host-key-next" } | { "kind": "auth", keygen: string, register: string, agent?: SshAgentStatus, } | { "kind": "ssh-missing", command: string | null, } | { "kind": "unsupported-platform", message: string, } | { "kind": "install-failed", message: string, } | { "kind": "install-locked" } | { "kind": "protocol-mismatch", message: string, } | { "kind": "internal", message: string, } | { "kind": "remote-shell", message: string, } | { "kind": "daemon-busy", message: string, } | { "kind": "port-unavailable", message: string, } | { "kind": "cancelled" } | { "kind": "already-connected" } | { "kind": "node", reason: SshNodeProblem, found: string | null, required: number, command: string, } | { "kind": "npm-missing", command: string, } | { "kind": "deps-install", message: string, } | { "kind": "daemon-stop", message: string, } | { "kind": "daemon-replace", message: string, } | { "kind": "daemon-unproven", message: string, } | { "kind": "daemon-unmanaged", message: string, } | { "kind": "daemon-data-in-use", message: string, } | { "kind": "daemon-running", pid: number, } | { "kind": "failed", message: string, });

/**
 * `{ ok: true }` of a forget: the saved entry is gone. This PC's host-key pins and ssh settings stay as they are.
 */
export type SshForgetDone = { ok: true, };

/**
 * `{ ok: false, message, notice? }` of a forget that could not finish: the server stays saved.
 */
export type SshForgetFailed = { ok: false, message: string, notice?: SshMessage, };

/**
 * `connections/ssh/forget`: the saved entry is removed, or why it could not be (a typed answer, so the reason reaches the window
 * by code).
 */
export type SshForgetResult = SshForgetFailed | SshForgetDone;

/**
 * One server on the way to the target (a ProxyJump hop, then the target itself).
 */
export type SshHopKey = { name: string, role: SshHopRole, status: SshHopStatus, fingerprint?: string, keyType?: string, };

export type SshHopRole = "jump" | "target";

export type SshHopStatus = "trusted" | "unknown" | "changed" | "revoked" | "unreadable" | "pending";

/**
 * A saved SSH server. `open` is true while its server window is open.
 */
export type SshHost = { id: string, name: string,
/**
 * `alias`, `host`, `user@host` or `user@host:port`.
 */
target: string,
/**
 * Epoch ms; always written, `null` before the first connection.
 */
lastConnectedAt: number | null, open: boolean, settings?: SshHostSettings, };

/**
 * What the server's key looks like against this PC's known_hosts. `hops` is set when the connection goes through
 * a jump host: every key on the way.
 */
export type SshHostKeyCheck = { "status": "trusted", authority?: string, hops?: Array<SshHopKey>, } | { "status": "unknown", fingerprint: string, keyType: string, hops?: Array<SshHopKey>, } | { "status": "changed", previous: string, current: string, keyType: string,
/**
 * The name to type to confirm replacing the key.
 */
host: string,
/**
 * The exact command that forgets the old key.
 */
removeCommand: string,
/**
 * The old key is in EasyHub's own known_hosts, so EasyHub may replace it; `false`: only the command above does.
 */
replaceable: boolean, hops?: Array<SshHopKey>, } | { "status": "revoked", fingerprint: string, host: string, } | { "status": "unreachable", message: string, notice?: SshMessage, sshMissing?: SshMissing, };

/**
 * What a saved server remembers besides its name and address.
 */
export type SshHostSettings = {
/**
 * `server`: the server's daemon runs models with the logins stored on the server; absent or `pc`: with this PC's.
 */
modelLogin?: SshModelLogin,
/**
 * Server folder the session opens in: `~`, `~/x` or an absolute server path.
 */
remoteCwd?: string,
/**
 * Private key file on this PC (passed to ssh with `-i`).
 */
identityFile?: string,
/**
 * Re-dial the tunnel when it drops; on unless `false`.
 */
autoReconnect?: boolean,
/**
 * Model providers this server may use through this PC; `null` or absent: every provider enabled on this PC.
 */
allowedProviders?: Array<string> | null,
/**
 * Minutes the server keeps its work after the connection drops (1-10080, default 30).
 */
graceMinutes?: number, };

export type SshInspectParams = { target: string, };

/**
 * The host-key pre-check of one address. `attemptId` is minted by the core and bound to the asking connection: connecting,
 * cancelling and stopping a daemon all name it, and the core connects only to the address and key it inspected.
 */
export type SshInspection = { attemptId: string, check: SshHostKeyCheck, summary?: SshConfigSummary, };

/**
 * Why the server's stored keys cannot be read (its keyring is locked, or its private secrets store is unsafe): the sanitized
 * issue the server's setup reports. Never holds a secret.
 */
export type SshKeychainIssue = { state: string,
/**
 * For an unsafe private store: `permissions`, `owner` or `type`.
 */
kind?: string,
/**
 * The server's fixed, translatable hint.
 */
message: string,
/**
 * The server's secrets folder to repair.
 */
path?: string, };

/**
 * The local half of a cleanup that also forgets the server: whether its saved entry was removed (the remote half is the
 * cleanup's own result). When it failed the server stays saved so Forget can be retried.
 */
export type SshLocalForget = { ok: boolean, error?: string, notice?: SshMessage, };

/**
 * The connection log of one server (ring buffer, secrets removed). `copyText` is the same text with the server's user and
 * host replaced by `<server>`.
 */
export type SshLogView = { lines: Array<string>, copyText: string, };

/**
 * A message the interface words in the user's language: `code` is a stable name (the set is the `message` lists, exported to
 * TypeScript as `sshMessages`) that picks the text, `params` fill the names and numbers in it. The sentence
 * the sender also has in English is only a fallback for logs and for a code a client does not know.
 */
export type SshMessage = { code: string, params: { [key in string]?: string }, };

/**
 * Where ssh was not found, and the command that installs it when there is one.
 */
export type SshMissing = { command: string | null, };

/**
 * Whose provider logins a server's models run on: this PC's (the default) or the server's own.
 */
export type SshModelLogin = "pc" | "server";

/**
 * Why the server's Node is unusable.
 */
export type SshNodeProblem = "missing" | "too-old";

/**
 * `connections/ssh/openEphemeral`: a dev window for `EASYHUB_SSH_TARGET`, not remembered.
 */
export type SshOpenEphemeralParams = { target: string, name: string, };

/**
 * Where an ssh attempt is: reaching the server, checking it, installing, starting its daemon.
 */
export type SshPhase = "connect" | "check" | "install" | "start" | "ready";

export type SshProgress = { attemptId: string, phase: SshPhase, detail?: string, };

/**
 * The tail of the server's `daemon.log`, fetched over ssh.
 */
export type SshServerLog = SshServerLogText | SshServerLogFailed;

/**
 * `{ ok: false, message }` of a server log read.
 */
export type SshServerLogFailed = { ok: false, message: string, };

/**
 * `{ ok: true, text, copyText }` of a server log read.
 */
export type SshServerLogText = { ok: true, text: string, copyText: string, };

/**
 * One provider login stored on a server (its daemon's own config).
 */
export type SshServerLogin = { id: string, name: string, kind: SshServerLoginKind, signedIn: boolean,
/**
 * An API key's effective source on the server, when it reports one.
 */
credentialSource?: SshCredentialSource,
/**
 * The key comes from the server's environment: it cannot be changed or removed here.
 */
fromEnvironment?: boolean,
/**
 * The key is kept in the server's private secrets file (the server has no OS keychain).
 */
storedInPrivateFile?: boolean,
/**
 * A custom provider of the server's own (an `api` row): its key is saved and the provider removed through the
 * custom-provider operations, not the built-in key ones.
 */
custom?: boolean,
/**
 * A custom provider that needs no key at all.
 */
keyless?: boolean,
/**
 * A signed-in subscription's account as the server knows it (its email).
 */
identity?: string, };

export type SshServerLoginCompleteParams = { id: string, flowId: string, redirectUrl: string, };

/**
 * A subscription login running on the server; `forwarded`: the provider's localhost callback port is forwarded from this PC
 * while it is pending.
 */
export type SshServerLoginFlow = { flowId: string, provider: string, state: SshServerLoginFlowState, url: string | null, error: string | null, forwarded: boolean,
/**
 * The device code the provider's page asks for, when the URL does not carry it.
 */
userCode?: string,
/**
 * Whether a pasted address or code can complete the login (absent: unknown, offered).
 */
manualCodeSupported?: boolean,
/**
 * Set by `connections/ssh/serverLoginBegin`: the address the renderer opens with the existing `openExternal` call.
 */
openUrl?: string, };

/**
 * `connections/ssh/serverLoginStatus`, `serverLoginCancel`.
 */
export type SshServerLoginFlowParams = { id: string, flowId: string, };

export type SshServerLoginFlowState = "pending" | "complete" | "failed" | "cancelled" | "expired";

export type SshServerLoginKind = "oauth" | "api";

/**
 * `connections/ssh/serverLoginBegin`, `serverLoginLogout`, `serverLoginRemoveCustom`.
 */
export type SshServerLoginProviderParams = { id: string, provider: string, };

export type SshServerLoginSaveKeyParams = { id: string, provider: string, key: string, };

/**
 * `connections/ssh/serverLoginUpdated`.
 */
export type SshServerLoginUpdatedParams = { id: string, flow: SshServerLoginFlow, };

/**
 * The server's logins as the settings dialog shows them. `connected`: the server's window is attached; `modelLogin`: the
 * mode its daemon runs in now; `providers` only when it runs with the server's own logins.
 */
export type SshServerLogins = { connected: boolean, modelLogin: SshModelLogin | null,
/**
 * Running sessions on the server (`null` when unknown).
 */
busySessions: number | null, providers: Array<SshServerLogin> | null,
/**
 * Set when the server's credential storage needs attention.
 */
keychain?: SshKeychainIssue, };

export type SshUpdateSettingsParams = { id: string, settings: SshHostSettings, };

/**
 * One window of `windowFocus`.
 */
export type WindowFocusEntry = { connectionId: string, visible: boolean, focused: boolean,
/**
 * Every session the window shows on screen (one per pane of a split view); empty when it shows none.
 */
sessionIds: Array<string>, };

/**
 * The value of `host/state/set` key `windowFocus`: every window, for the server notifier's "is it on screen" rule.
 */
export type WindowFocusValue = { windows: Array<WindowFocusEntry>, };
