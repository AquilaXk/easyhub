//! Project branch/worktree, agent, room, instructions, and connector client methods.

macro_rules! rows {
    ($cb:ident ! (@acc { $($acc:tt)* } $rest:tt)) => {
        $cb!(@acc {
            $($acc)*
            /// Today's session read action `inspectProjectBranch`.
            ProjectInspectProjectBranch => "project/inspectProjectBranch" {
                params: ProjectInspectProjectBranchParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getProjectBranchMenu`.
            ProjectGetProjectBranchMenu => "project/getProjectBranchMenu" {
                params: ProjectGetProjectBranchMenuParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getProjectConnectors`.
            ProjectGetProjectConnectors => "project/getProjectConnectors" {
                params: ProjectGetProjectConnectorsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listWorktrees`.
            ProjectListWorktrees => "project/listWorktrees" {
                params: ProjectListWorktreesParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `previewWorktreeCleanup`.
            ProjectPreviewWorktreeCleanup => "project/previewWorktreeCleanup" {
                params: ProjectPreviewWorktreeCleanupParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `selectProjectBranch`.
            ProjectSelectProjectBranch => "project/selectProjectBranch" {
                params: ProjectSelectProjectBranchParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `mergeProjectBranch`.
            ProjectMergeProjectBranch => "project/mergeProjectBranch" {
                params: ProjectMergeProjectBranchParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `manageProjectBranch`.
            ProjectManageProjectBranch => "project/manageProjectBranch" {
                params: ProjectManageProjectBranchParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `removeWorktree`.
            ProjectRemoveWorktree => "project/removeWorktree" {
                params: ProjectRemoveWorktreeParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `pruneWorktrees`.
            ProjectPruneWorktrees => "project/pruneWorktrees" {
                params: ProjectPruneWorktreesParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `deleteWorktree`.
            ProjectDeleteWorktree => "project/deleteWorktree" {
                params: ProjectDeleteWorktreeParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setArchivedSessionWorktrees`.
            ProjectSetArchivedSessionWorktrees => "project/setArchivedSessionWorktrees" {
                params: ProjectSetArchivedSessionWorktreesParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `setProjectConnectorEnabled`.
            ProjectSetProjectConnectorEnabled => "project/setProjectConnectorEnabled" {
                params: ProjectSetProjectConnectorEnabledParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `agentDefinitionPresence`.
            AgentAgentDefinitionPresence => "agent/agentDefinitionPresence" {
                params: AgentAgentDefinitionPresenceParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session read action `archivedAgentIdentities`.
            AgentArchivedAgentIdentities => "agent/archivedAgentIdentities" {
                params: AgentArchivedAgentIdentitiesParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getAgentDefinition`.
            AgentGetAgentDefinition => "agent/getAgentDefinition" {
                params: AgentGetAgentDefinitionParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getAgentAvatarImage`.
            AgentGetAgentAvatarImage => "agent/getAgentAvatarImage" {
                params: AgentGetAgentAvatarImageParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getAgentConnectors`.
            AgentGetAgentConnectors => "agent/getAgentConnectors" {
                params: AgentGetAgentConnectorsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getAgentAlwaysAllowedTools`.
            AgentGetAgentAlwaysAllowedTools => "agent/getAgentAlwaysAllowedTools" {
                params: AgentGetAgentAlwaysAllowedToolsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getAgentConnectorTools`.
            AgentGetAgentConnectorTools => "agent/getAgentConnectorTools" {
                params: AgentGetAgentConnectorToolsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getAgentPermissions`.
            AgentGetAgentPermissions => "agent/getAgentPermissions" {
                params: AgentGetAgentPermissionsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getLeadPersona`.
            AgentGetLeadPersona => "agent/getLeadPersona" {
                params: AgentGetLeadPersonaParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getLeadAgentBody`.
            AgentGetLeadAgentBody => "agent/getLeadAgentBody" {
                params: AgentGetLeadAgentBodyParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getLeadStatus`.
            AgentGetLeadStatus => "agent/getLeadStatus" {
                params: AgentGetLeadStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getLeadHomeRoute`.
            AgentGetLeadHomeRoute => "agent/getLeadHomeRoute" {
                params: AgentGetLeadHomeRouteParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session read action `getLeadAppearance`.
            AgentGetLeadAppearance => "agent/getLeadAppearance" {
                params: AgentGetLeadAppearanceParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveAgentDefinition`.
            AgentSaveAgentDefinition => "agent/saveAgentDefinition" {
                params: AgentSaveAgentDefinitionParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `deleteAgentDefinition`.
            AgentDeleteAgentDefinition => "agent/deleteAgentDefinition" {
                params: AgentDeleteAgentDefinitionParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `restoreAgentDefinition`.
            AgentRestoreAgentDefinition => "agent/restoreAgentDefinition" {
                params: AgentRestoreAgentDefinitionParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `purgeAgentDefinition`.
            AgentPurgeAgentDefinition => "agent/purgeAgentDefinition" {
                params: AgentPurgeAgentDefinitionParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `setAgentConnectors`.
            AgentSetAgentConnectors => "agent/setAgentConnectors" {
                params: AgentSetAgentConnectorsParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setAgentConnectorEnabled`.
            AgentSetAgentConnectorEnabled => "agent/setAgentConnectorEnabled" {
                params: AgentSetAgentConnectorEnabledParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setAgentConnectorToolPermission`.
            AgentSetAgentConnectorToolPermission => "agent/setAgentConnectorToolPermission" {
                params: AgentSetAgentConnectorToolPermissionParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setAgentPermission`.
            AgentSetAgentPermission => "agent/setAgentPermission" {
                params: AgentSetAgentPermissionParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `recordAgentApprovalAudit`.
            AgentRecordAgentApprovalAudit => "agent/recordAgentApprovalAudit" {
                params: AgentRecordAgentApprovalAuditParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `saveLeadPersona`.
            AgentSaveLeadPersona => "agent/saveLeadPersona" {
                params: AgentSaveLeadPersonaParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveLeadAgentBody`.
            AgentSaveLeadAgentBody => "agent/saveLeadAgentBody" {
                params: AgentSaveLeadAgentBodyParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setLeadCreated`.
            AgentSetLeadCreated => "agent/setLeadCreated" {
                params: AgentSetLeadCreatedParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveLeadIdentity`.
            AgentSaveLeadIdentity => "agent/saveLeadIdentity" {
                params: AgentSaveLeadIdentityParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setLeadAppearance`.
            AgentSetLeadAppearance => "agent/setLeadAppearance" {
                params: AgentSetLeadAppearanceParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getBotOrder`.
            ConfigGetBotOrder => "config/getBotOrder" {
                params: ConfigGetBotOrderParams,
                result: BotOrder,
                scope: thread_or_shared_read(thread_id, "config"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setBotOrder`; answers the order as stored.
            ConfigSetBotOrder => "config/setBotOrder" {
                params: ConfigSetBotOrderParams,
                result: BotOrder,
                scope: thread_or_global(thread_id, "config"),
                class: C2,
                mutation: op(Config),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `openAgentHome`.
            AgentHomeOpen => "agent/home/open" {
                params: AgentHomeOpenParams,
                result: JsonValue,
                scope: keyed("agentHome", agent_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `resetAgentHome`.
            AgentHomeReset => "agent/home/reset" {
                params: AgentHomeResetParams,
                result: JsonValue,
                scope: keyed("agentHome", agent_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `listAgentMemory`.
            AgentMemoryList => "agent/memory/list" {
                params: AgentMemoryListParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Revision mismatch → `preconditionFailed`.
            AgentMemoryDelete => "agent/memory/delete" {
                params: AgentMemoryDeleteParams,
                result: JsonValue,
                scope: keyed("agentMemory", agent_id),
                class: C2,
                mutation: op(Agent),
                origins: [Local, Ssh],
            },
            /// Snapshot read; section `agentPool` is the source.
            AgentPoolList => "agent/pool/list" {
                params: AgentPoolListParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's `agentRoomAction('create', …)`.
            RoomCreate => "room/create" {
                params: RoomCreateParams,
                result: JsonValue,
                scope: global("room"),
                class: C2,
                mutation: op(Room),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `agentRoomAction('update', …)`.
            RoomUpdate => "room/update" {
                params: RoomUpdateParams,
                result: JsonValue,
                scope: global("room"),
                class: C2,
                mutation: op(Room),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `agentRoomAction('continue', …)`.
            RoomContinue => "room/continue" {
                params: RoomContinueParams,
                result: JsonValue,
                scope: global("room"),
                class: C2,
                mutation: op(Room),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `agentRoomAction('leave', …)`.
            RoomLeave => "room/leave" {
                params: RoomLeaveParams,
                result: JsonValue,
                scope: global("room"),
                class: C2,
                mutation: op(Room),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `submitToSession` on a room log (`session-host.ts:1089-1091` → `agentRooms.send`): a user's message posted
            /// into the room and routed to its members; the reply is `true`.
            RoomSend => "room/send" {
                params: RoomSendParams,
                result: JsonValue,
                scope: global("room"),
                class: C2,
                mutation: op(Room),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `agentRoomAction('reset', …)`: the room's log starts over, its members' sessions are emptied.
            RoomReset => "room/reset" {
                params: RoomResetParams,
                result: JsonValue,
                scope: global("room"),
                class: C2,
                mutation: op(Room),
                origins: [Local, Ssh, Relay],
            },
            /// Today's `agentRoomAction('remove', …)`.
            RoomRemove => "room/remove" {
                params: RoomRemoveParams,
                result: JsonValue,
                scope: global("room"),
                class: C2,
                mutation: op(Room),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listInstructionFiles`.
            InstructionsListInstructionFiles => "instructions/listInstructionFiles" {
                params: InstructionsListInstructionFilesParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getInstructionFile`.
            InstructionsGetInstructionFile => "instructions/getInstructionFile" {
                params: InstructionsGetInstructionFileParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveInstructionFile`.
            InstructionsSaveInstructionFile => "instructions/saveInstructionFile" {
                params: InstructionsSaveInstructionFileParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Instructions),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `resetInstructionFile`.
            InstructionsResetInstructionFile => "instructions/resetInstructionFile" {
                params: InstructionsResetInstructionFileParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Instructions),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setInstructionFiles`.
            InstructionsSetInstructionFiles => "instructions/setInstructionFiles" {
                params: InstructionsSetInstructionFilesParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Instructions),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listConnectorTools`.
            ConnectorListConnectorTools => "connector/listConnectorTools" {
                params: ConnectorListConnectorToolsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `addConnectorAccount`.
            ConnectorAddConnectorAccount => "connector/addConnectorAccount" {
                params: ConnectorAddConnectorAccountParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Connector),
                origins: [Local, Ssh, Relay],
            },
        } $rest);
    };
}

pub(super) use rows;
