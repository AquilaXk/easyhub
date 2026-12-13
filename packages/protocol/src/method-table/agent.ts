// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const agentClientMethods = [
  {
    "class": "C1",
    "method": "project/inspectProjectBranch",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectInspectProjectBranchParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "project/getProjectBranchMenu",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectGetProjectBranchMenuParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "project/getProjectConnectors",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectGetProjectConnectorsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "project/listWorktrees",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectListWorktreesParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "project/previewWorktreeCleanup",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectPreviewWorktreeCleanupParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "project/selectProjectBranch",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectSelectProjectBranchParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "project/mergeProjectBranch",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectMergeProjectBranchParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "project/manageProjectBranch",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectManageProjectBranchParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "project/removeWorktree",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectRemoveWorktreeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "project/pruneWorktrees",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectPruneWorktreesParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "project/deleteWorktree",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectDeleteWorktreeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "project/setArchivedSessionWorktrees",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ProjectSetArchivedSessionWorktreesParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "project/setProjectConnectorEnabled",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectSetProjectConnectorEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "agent/agentDefinitionPresence",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "AgentAgentDefinitionPresenceParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/archivedAgentIdentities",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentArchivedAgentIdentitiesParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getAgentDefinition",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetAgentDefinitionParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getAgentAvatarImage",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetAgentAvatarImageParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getAgentConnectors",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetAgentConnectorsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getAgentAlwaysAllowedTools",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetAgentAlwaysAllowedToolsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getAgentConnectorTools",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetAgentConnectorToolsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getAgentPermissions",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetAgentPermissionsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getLeadPersona",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetLeadPersonaParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getLeadAgentBody",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetLeadAgentBodyParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getLeadStatus",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetLeadStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getLeadHomeRoute",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "AgentGetLeadHomeRouteParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "agent/getLeadAppearance",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentGetLeadAppearanceParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "agent/saveAgentDefinition",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSaveAgentDefinitionParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/deleteAgentDefinition",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentDeleteAgentDefinitionParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/restoreAgentDefinition",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentRestoreAgentDefinitionParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/purgeAgentDefinition",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "AgentPurgeAgentDefinitionParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/setAgentConnectors",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSetAgentConnectorsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/setAgentConnectorEnabled",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSetAgentConnectorEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/setAgentConnectorToolPermission",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSetAgentConnectorToolPermissionParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/setAgentPermission",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSetAgentPermissionParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/recordAgentApprovalAudit",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "AgentRecordAgentApprovalAuditParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/saveLeadPersona",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSaveLeadPersonaParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/saveLeadAgentBody",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSaveLeadAgentBodyParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/setLeadCreated",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSetLeadCreatedParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/saveLeadIdentity",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSaveLeadIdentityParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "agent/setLeadAppearance",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentSetLeadAppearanceParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "config/getBotOrder",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigGetBotOrderParams",
    "result": "BotOrder",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C2",
    "method": "config/setBotOrder",
    "mutation": {
      "domain": "config",
      "kind": "op"
    },
    "opScope": {
      "domain": "config",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConfigSetBotOrderParams",
    "result": "BotOrder",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "agent/home/open",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentHomeOpenParams",
    "result": "JsonValue",
    "scope": {
      "field": "agentId",
      "kind": "keyed",
      "namespace": "agentHome"
    }
  },
  {
    "class": "C2",
    "method": "agent/home/reset",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentHomeResetParams",
    "result": "JsonValue",
    "scope": {
      "field": "agentId",
      "kind": "keyed",
      "namespace": "agentHome"
    }
  },
  {
    "class": "C1",
    "method": "agent/memory/list",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "AgentMemoryListParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "agent/memory/delete",
    "mutation": {
      "domain": "agent",
      "kind": "op"
    },
    "opScope": {
      "domain": "agent",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "AgentMemoryDeleteParams",
    "result": "JsonValue",
    "scope": {
      "field": "agentId",
      "kind": "keyed",
      "namespace": "agentMemory"
    }
  },
  {
    "class": "C1",
    "method": "agent/pool/list",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "AgentPoolListParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "room/create",
    "mutation": {
      "domain": "room",
      "kind": "op"
    },
    "opScope": {
      "domain": "room",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RoomCreateParams",
    "result": "JsonValue",
    "scope": {
      "key": "room",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "room/update",
    "mutation": {
      "domain": "room",
      "kind": "op"
    },
    "opScope": {
      "domain": "room",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RoomUpdateParams",
    "result": "JsonValue",
    "scope": {
      "key": "room",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "room/continue",
    "mutation": {
      "domain": "room",
      "kind": "op"
    },
    "opScope": {
      "domain": "room",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RoomContinueParams",
    "result": "JsonValue",
    "scope": {
      "key": "room",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "room/leave",
    "mutation": {
      "domain": "room",
      "kind": "op"
    },
    "opScope": {
      "domain": "room",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RoomLeaveParams",
    "result": "JsonValue",
    "scope": {
      "key": "room",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "room/send",
    "mutation": {
      "domain": "room",
      "kind": "op"
    },
    "opScope": {
      "domain": "room",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RoomSendParams",
    "result": "JsonValue",
    "scope": {
      "key": "room",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "room/reset",
    "mutation": {
      "domain": "room",
      "kind": "op"
    },
    "opScope": {
      "domain": "room",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RoomResetParams",
    "result": "JsonValue",
    "scope": {
      "key": "room",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "room/remove",
    "mutation": {
      "domain": "room",
      "kind": "op"
    },
    "opScope": {
      "domain": "room",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RoomRemoveParams",
    "result": "JsonValue",
    "scope": {
      "key": "room",
      "kind": "global"
    }
  },
  {
    "class": "C1",
    "method": "instructions/listInstructionFiles",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "InstructionsListInstructionFilesParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "instructions/getInstructionFile",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "InstructionsGetInstructionFileParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "instructions/saveInstructionFile",
    "mutation": {
      "domain": "instructions",
      "kind": "op"
    },
    "opScope": {
      "domain": "instructions",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "InstructionsSaveInstructionFileParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "instructions/resetInstructionFile",
    "mutation": {
      "domain": "instructions",
      "kind": "op"
    },
    "opScope": {
      "domain": "instructions",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "InstructionsResetInstructionFileParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "instructions/setInstructionFiles",
    "mutation": {
      "domain": "instructions",
      "kind": "op"
    },
    "opScope": {
      "domain": "instructions",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "InstructionsSetInstructionFilesParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "connector/listConnectorTools",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConnectorListConnectorToolsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connector/addConnectorAccount",
    "mutation": {
      "domain": "connector",
      "kind": "op"
    },
    "opScope": {
      "domain": "connector",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ConnectorAddConnectorAccountParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  }
] as const;
