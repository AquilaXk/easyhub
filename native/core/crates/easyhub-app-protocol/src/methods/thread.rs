//! Core control, feed, op, blob, model, thread, and turn client methods.

macro_rules! rows {
    ($cb:ident ! (@acc { $($acc:tt)* } $rest:tt)) => {
        $cb!(@acc {
            $($acc)*
            /// Handshake and version gate (P §4.4).
            Initialize => "initialize" {
                params: v1::InitializeParams,
                result: v1::InitializeResponse,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Subscribes the app feed; replay or `app/snapshot`.
            AppSubscribe => "app/subscribe" {
                params: v2::feed::AppSubscribeParams,
                result: v2::feed::AppSubscribeResponse,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Subscribes a scoped feed whose id is known (`login:`, `media:`, `lsp:`).
            FeedSubscribe => "feed/subscribe" {
                params: v2::feed::FeedSubscribeParams,
                result: v2::feed::FeedSubscribeResponse,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Ends a scoped-feed subscription.
            FeedUnsubscribe => "feed/unsubscribe" {
                params: v2::feed::FeedUnsubscribeParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Reads live subscription heads without replacing any subscription.
            FeedHeads => "feed/heads" {
                params: v2::feed::FeedHeadsParams,
                result: v2::feed::FeedHeadsResponse,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Outcome of mutations whose response was lost; `fence` makes `notApplied` final (P §9.4).
            OpStatus => "op/status" {
                params: v2::op::OpStatusParams,
                result: v2::op::OpStatusResponse,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// One page of a blob; not a mutation.
            BlobRead => "blob/read" {
                params: v2::op::BlobReadParams,
                result: v2::op::BlobReadResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// One upload chunk; content-addressed, not a mutation. The chunks of one blob are applied one at a time in arrival order.
            BlobPut => "blob/put" {
                params: v2::op::BlobPutParams,
                result: v2::feed::EmptyResult,
                scope: keyed("blobUpload", digest),
                class: C2,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Model catalog rows; pager of section `modelCatalog`.
            ModelList => "model/list" {
                params: ModelListParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's `submitFeedback`.
            FeedbackUpload => "feedback/upload" {
                params: FeedbackUploadParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Feedback),
                origins: [Local, Ssh, Relay],
            },
            /// Secret answer of a `provide-secret` human gate, from a local or SSH desktop, never a paired relay.
            ApprovalProvideSecret => "approval/provideSecret" {
                params: v2::approval::ApprovalProvideSecretParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: op(Approval),
                origins: [Local, Ssh],
            },
            /// Channel-bridge tool call (P §12.1).
            ChannelCall => "channel/call" {
                params: v2::domain::ChannelCallParams,
                result: JsonValue,
                scope: channel_call,
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh],
            },
            /// One route write for a thread, an agent or the default (R15). `route` is a `ModelSelection` or today's route value.
            RouteSet => "route/set" {
                params: RouteSetParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Fast mode for a thread or the default (R15); `toggleFast` is a client-side flip.
            FastSet => "fast/set" {
                params: FastSetParams,
                result: JsonValue,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// New thread; with `initialInput` also its first turn.
            ThreadStart => "thread/start" {
                params: v2::thread::ThreadStartParams,
                result: v2::thread::ThreadStartResponse,
                scope: none,
                class: C2,
                mutation: op(Core),
                origins: [Local, Ssh, Relay],
            },
            /// The only call that creates a thread subscription (P §6.3). A relay phone subscribes
            /// through Node's relay-handled `setVisibleSessions` (`remote-relay-client-calls.ts`),
            /// which the inventory maps to this call and `thread/unsubscribe`.
            ThreadResume => "thread/resume" {
                params: v2::thread::ThreadResumeParams,
                result: v2::thread::ThreadResumeResponse,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Ends the subscription; never stops work (X10).
            ThreadUnsubscribe => "thread/unsubscribe" {
                params: v2::thread::ThreadIdParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Paged list rows.
            ThreadList => "thread/list" {
                params: v2::thread::ThreadListParams,
                result: v2::thread::ThreadListResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// One snapshot, no subscription.
            ThreadRead => "thread/read" {
                params: v2::thread::ThreadReadParams,
                result: v2::thread::ThreadReadResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Turn pages.
            ThreadTurnsList => "thread/turns/list" {
                params: v2::thread::ThreadTurnsListParams,
                result: v2::thread::ThreadTurnsListResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// History pages; never changes a subscription.
            ThreadItemsList => "thread/items/list" {
                params: v2::thread::ThreadItemsListParams,
                result: v2::thread::ThreadItemsListResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Full items including blob-stubbed fields.
            ThreadItemsRead => "thread/items/read" {
                params: v2::thread::ThreadItemsReadParams,
                result: v2::thread::ThreadItemsReadResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's `session.read{attachmentHistory}`.
            ThreadAttachmentList => "thread/attachment/list" {
                params: v2::thread::ThreadPageParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's `session.read{messageStart}`.
            ThreadModelMessagesList => "thread/modelMessages/list" {
                params: v2::thread::ThreadModelMessagesListParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's `readSessionFinalAnswer`.
            ThreadFinalAnswerRead => "thread/finalAnswer/read" {
                params: v2::thread::ThreadFinalAnswerReadParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's `markSessionRead`.
            ThreadReadStateUpdate => "thread/readState/update" {
                params: v2::thread::ThreadReadStateUpdateParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `searchSessionContent`.
            ThreadSearch => "thread/search" {
                params: v2::thread::ThreadSearchParams,
                result: JsonValue,
                scope: none,
                class: C3,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Rename.
            ThreadNameSet => "thread/name/set" {
                params: v2::thread::ThreadNameSetParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Favorite and project.
            ThreadMetadataUpdate => "thread/metadata/update" {
                params: v2::thread::ThreadMetadataUpdateParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Archive.
            ThreadArchive => "thread/archive" {
                params: v2::thread::ThreadOpParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Unarchive.
            ThreadUnarchive => "thread/unarchive" {
                params: v2::thread::ThreadOpParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Delete; `ifIdle` answers `{deleted: false, reason}` when not idle, never an error.
            ThreadDelete => "thread/delete" {
                params: v2::thread::ThreadDeleteParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Inherit into a new or an empty thread; the source is untouched.
            ThreadFork => "thread/fork" {
                params: v2::thread::ThreadForkParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Continue in another model.
            ThreadContinueInModel => "thread/continueInModel" {
                params: v2::thread::ThreadContinueInModelParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// The ranges a positioned subscription wants to hold; granted by `thread/window/changed`.
            ThreadWindowSet => "thread/window/set" {
                params: v2::thread::ThreadWindowSetParams,
                result: v2::thread::ThreadWindowSetResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// The prompts a rewind can name, newest first, from the stored history.
            ThreadRewindTargetsList => "thread/rewindTargets/list" {
                params: v2::thread::ThreadRewindTargetsListParams,
                result: v2::thread::ThreadRewindTargetsListResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Item-granular rewind (X8).
            ThreadRewind => "thread/rewind" {
                params: v2::thread::ThreadRewindParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Clear history.
            ThreadClear => "thread/clear" {
                params: v2::thread::ThreadClearParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Answers when the compaction turn has started.
            ThreadCompactStart => "thread/compact/start" {
                params: v2::thread::ThreadCompactStartParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `restoreQueued`.
            ThreadQueueDelete => "thread/queue/delete" {
                params: v2::thread::ThreadQueueDeleteParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `answerApprovalNotification`: a notification's Allow or Deny on the approval the thread shows. Allow is taken only
            /// where the PC's card allows once with a bare Enter, and answers with that card's decision; like a server-request response,
            /// it is not an op.
            ThreadApprovalAnswerNotification => "thread/approval/answerNotification" {
                params: v2::approval::ThreadApprovalAnswerNotificationParams,
                result: v2::approval::ThreadApprovalAnswerNotificationResponse,
                scope: thread(thread_id),
                class: C2,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's `resolveToolApprovalForSession`: a card's decision on the approval request it shows, answered once the thread took
            /// it or another decision had (`accepted`), as Node's serialized answer was; like a server-request response, it is not an op.
            ThreadApprovalAnswer => "thread/approval/answer" {
                params: v2::approval::ThreadApprovalAnswerParams,
                result: v2::approval::ThreadApprovalAnswerResponse,
                scope: thread(thread_id),
                class: C2,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Set the goal.
            ThreadGoalSet => "thread/goal/set" {
                params: v2::thread::ThreadGoalSetParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Clear the goal.
            ThreadGoalClear => "thread/goal/clear" {
                params: v2::thread::ThreadOpParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// The other `goalControl` actions.
            ThreadGoalControl => "thread/goal/control" {
                params: v2::thread::ThreadGoalControlParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Schedule a quota resume.
            ThreadQuotaResumeSchedule => "thread/quotaResume/schedule" {
                params: v2::thread::ThreadOpParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Cancel a quota resume.
            ThreadQuotaResumeCancel => "thread/quotaResume/cancel" {
                params: v2::thread::ThreadOpParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Stop one background shell job.
            ThreadBackgroundTerminalsTerminate => "thread/backgroundTerminals/terminate" {
                params: v2::thread::ThreadBackgroundTerminalParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Release an unconfirmed job.
            ThreadBackgroundTerminalsRelease => "thread/backgroundTerminals/release" {
                params: v2::thread::ThreadBackgroundTerminalParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Stop every background shell job of the thread.
            ThreadBackgroundTerminalsClean => "thread/backgroundTerminals/clean" {
                params: v2::thread::ThreadOpParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Start, or queue on a busy thread (X9).
            TurnStart => "turn/start" {
                params: v2::thread::TurnStartParams,
                result: v2::thread::TurnStartResponse,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Abort; C0 bypass, reply before durability (D-L1).
            TurnInterrupt => "turn/interrupt" {
                params: v2::thread::TurnInterruptParams,
                result: v2::thread::TurnInterruptResponse,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Prioritize a queued entry into the running turn.
            TurnSteer => "turn/steer" {
                params: v2::thread::TurnSteerParams,
                result: v2::thread::TurnSteerResponse,
                scope: none,
                class: C0,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// "Send now": a queued message takes over the running turn and starts the next one.
            TurnTakeover => "turn/takeover" {
                params: v2::thread::TurnTakeoverParams,
                result: v2::thread::TurnTakeoverResponse,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `retryFailedTurn`.
            TurnRetryFailed => "turn/retryFailed" {
                params: v2::thread::TurnRetryFailedParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `contextStatus`.
            ThreadContextStatus => "thread/contextStatus" {
                params: ThreadContextStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// What a front end's footer shows of a thread's route: the route with its cached quota windows and context share (`loadGatewayStatus`), and the limits of that route: quota windows, balance and the route's spend (`buildGatewayLimits`). Both are null when the thread has no route.
            StatuslineRead => "statusline/read" {
                params: v2::statusline::StatuslineReadParams,
                result: v2::statusline::StatuslineReadResult,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getSessionUsage`.
            ThreadGetSessionUsage => "thread/getSessionUsage" {
                params: ThreadGetSessionUsageParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getSessionWorktreeWork`.
            ThreadGetSessionWorktreeWork => "thread/getSessionWorktreeWork" {
                params: ThreadGetSessionWorktreeWorkParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session read action `inheritancePreflight`.
            ThreadInheritancePreflight => "thread/inheritancePreflight" {
                params: ThreadInheritancePreflightParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listShellJobs`.
            ThreadListShellJobs => "thread/listShellJobs" {
                params: ThreadListShellJobsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listStoppableShellJobs`.
            ThreadListStoppableShellJobs => "thread/listStoppableShellJobs" {
                params: ThreadListStoppableShellJobsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getBranchMenu`.
            ThreadGetBranchMenu => "thread/getBranchMenu" {
                params: ThreadGetBranchMenuParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `askSide`.
            ThreadAskSide => "thread/askSide" {
                params: ThreadAskSideParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `cancelSide`.
            ThreadCancelSide => "thread/cancelSide" {
                params: ThreadCancelSideParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `agentControl`.
            ThreadAgentControl => "thread/agentControl" {
                params: ThreadAgentControlParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `switchContext`.
            ThreadSwitchContext => "thread/switchContext" {
                params: ThreadSwitchContextParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `setCwd`.
            ThreadSetCwd => "thread/setCwd" {
                params: ThreadSetCwdParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `setEffort`.
            ThreadSetEffort => "thread/setEffort" {
                params: ThreadSetEffortParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setToolMode`.
            ThreadSetToolMode => "thread/setToolMode" {
                params: ThreadSetToolModeParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setWorkflow`.
            ThreadSetWorkflow => "thread/setWorkflow" {
                params: ThreadSetWorkflowParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setOrchestrationMode`.
            ThreadSetOrchestrationMode => "thread/setOrchestrationMode" {
                params: ThreadSetOrchestrationModeParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setOutputStyle`.
            ThreadSetOutputStyle => "thread/setOutputStyle" {
                params: ThreadSetOutputStyleParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `revertTurnReview`.
            ThreadRevertTurnReview => "thread/revertTurnReview" {
                params: ThreadRevertTurnReviewParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `revertTurnReviewFile`.
            ThreadRevertTurnReviewFile => "thread/revertTurnReviewFile" {
                params: ThreadRevertTurnReviewFileParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `revertTurnChanges`.
            ThreadRevertTurnChanges => "thread/revertTurnChanges" {
                params: ThreadRevertTurnChangesParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `reapplyTurnChanges`.
            ThreadReapplyTurnChanges => "thread/reapplyTurnChanges" {
                params: ThreadReapplyTurnChangesParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `clearSessionChangeHistory`.
            ThreadClearSessionChangeHistory => "thread/clearSessionChangeHistory" {
                params: ThreadClearSessionChangeHistoryParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `stageAttachmentOriginal`.
            ThreadStageAttachmentOriginal => "thread/stageAttachmentOriginal" {
                params: ThreadStageAttachmentOriginalParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `resizeImage`.
            ThreadResizeImage => "thread/resizeImage" {
                params: ThreadResizeImageParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// The local fixes of an image refusal (leave an image out, replace it, continue in a new branch without the earlier context,
            /// undo each) and the state of the restore check of a conversation's images, answered as `{ edits, newContextAt, gate }`. It
            /// edits the conversation's projection of its history and nothing else.
            ThreadImageRecovery => "thread/imageRecovery" {
                params: ThreadImageRecoveryParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `pushNotice`.
            ThreadPushNotice => "thread/pushNotice" {
                params: ThreadPushNoticeParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `setProgressHint`: the sticky hint line of the input row (the runtime section's `progressHint`); an empty text clears it.
            ThreadSetProgressHint => "thread/setProgressHint" {
                params: ThreadSetProgressHintParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session configure action `rememberPromptHistory`: the text joins the up-arrow history of the thread's folder; answers whether there was a text to keep.
            ThreadRememberPromptHistory => "thread/rememberPromptHistory" {
                params: ThreadRememberPromptHistoryParams,
                result: JsonValue,
                scope: thread(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `restoreOlderTranscript`: answers false, the core keeps the whole log (page with `thread/items/list`).
            ThreadRestoreOlderTranscript => "thread/restoreOlderTranscript" {
                params: ThreadRestoreTranscriptParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session configure action `restoreNewerTranscript`: as `thread/restoreOlderTranscript`.
            ThreadRestoreNewerTranscript => "thread/restoreNewerTranscript" {
                params: ThreadRestoreTranscriptParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session read action `getSettingsSnapshot`: every row of the settings picker in one read (including `voice: { enabled }`); a row that cannot be read is null.
            ConfigGetSettingsSnapshot => "config/getSettingsSnapshot" {
                params: ConfigGetSettingsSnapshotParams,
                result: JsonValue,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session configure action `requestWorktree`.
            ThreadRequestWorktree => "thread/requestWorktree" {
                params: ThreadRequestWorktreeParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `mergeWorkspace`.
            ThreadMergeWorkspace => "thread/mergeWorkspace" {
                params: ThreadMergeWorkspaceParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `selectBranch`.
            ThreadSelectBranch => "thread/selectBranch" {
                params: ThreadSelectBranchParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Thread),
                origins: [Local, Ssh, Relay],
            },
        } $rest);
    };
}

pub(super) use rows;
