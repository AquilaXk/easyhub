// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const remoteClientMethods = [
  {
    "class": "C2",
    "method": "connections/subscribe",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsSubscribeParams",
    "result": "v2::feed::Subscription",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/unsubscribe",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsUnsubscribeParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/list",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsNoParams",
    "result": "Vec<SshHost>",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/rename",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsRenameParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/forget",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsIdParams",
    "result": "SshForgetResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/open",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsIdParams",
    "result": "SshConnectResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/configHosts",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsNoParams",
    "result": "Vec<SshConfigHost>",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/inspect",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshInspectParams",
    "result": "SshInspection",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/connect",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshConnectParams",
    "result": "SshConnectResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/cancel",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshCancelParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/askpassReply",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshAskpassReplyParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/cleanup",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshCleanupParams",
    "result": "SshCleanupResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/updateSettings",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshUpdateSettingsParams",
    "result": "SshHost",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/diagnosticsLog",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshDiagnosticsRefParams",
    "result": "SshLogView",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/diagnosticsCopy",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshDiagnosticsRefParams",
    "result": "SshDiagnosticsText",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/serverLog",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshDiagnosticsRefParams",
    "result": "SshServerLog",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/serverLogins",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsIdParams",
    "result": "SshServerLogins",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/serverLoginBegin",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshServerLoginProviderParams",
    "result": "SshServerLoginFlow",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/serverLoginStatus",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshServerLoginFlowParams",
    "result": "SshServerLoginFlow",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/serverLoginComplete",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshServerLoginCompleteParams",
    "result": "SshServerLoginFlow",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/serverLoginCancel",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshServerLoginFlowParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/serverLoginSaveKey",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshServerLoginSaveKeyParams",
    "result": "SshServerLogins",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/serverLoginLogout",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshServerLoginProviderParams",
    "result": "SshServerLogins",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/serverLoginRemoveCustom",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshServerLoginProviderParams",
    "result": "SshServerLogins",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ssh/openEphemeral",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "SshOpenEphemeralParams",
    "result": "SshConnectResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/link/get",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionIdParams",
    "result": "Option<ConnectionLinkView>",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/link/retry",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionIdParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/link/retryNow",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionIdParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/link/requestSignIn",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionIdParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ports/list",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionIdParams",
    "result": "ServerPortsView",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ports/forward",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "PortsForwardParams",
    "result": "PortForward",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ports/stop",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "PortsStopParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/ports/dismiss",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "PortsDismissParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/restore/get",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsNoParams",
    "result": "ConnectionsRestoreState",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/restore/set",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsRestoreState",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/restore/progress",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsNoParams",
    "result": "Vec<ServerRestoreProgress>",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "connections/endpoint",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionIdParams",
    "result": "ConnectionEndpoint",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "remoteHosts/list",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsNoParams",
    "result": "Vec<RemoteHost>",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "remoteHosts/redeemCode",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "RemoteHostRedeemParams",
    "result": "RemoteHostRedeemed",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "remoteHosts/rename",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsRenameParams",
    "result": "RemoteHost",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "remoteHosts/forget",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsIdParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "remoteHosts/touch",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "ConnectionsIdParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "remoteHosts/presence",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "RemoteHostPresenceParams",
    "result": "RemoteHostPresenceResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/setEnabled",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "RemoteAccessSetEnabledParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/setName",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "RemoteAccessSetNameParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/setClientAlias",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "RemoteAccessSetClientAliasParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/rotate",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "RemoteAccessRotateParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/resolveClaim",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "RemoteAccessResolveClaimParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/pairCode",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "RemoteAccessPairCodeParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/revokeClient",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "RemoteAccessRevokeClientParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/settleOwedControllerKeys",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "RemoteAccessSettleOwedControllerKeysParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/deliverScreenControllerKey",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RemoteAccessDeliverScreenControllerKeyParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C1",
    "method": "remoteAccess/pushPublicKey",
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
    "params": "RemoteAccessPushPublicKeyParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/registerPushSubscription",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RemoteAccessRegisterPushSubscriptionParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/removePushSubscription",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RemoteAccessRemovePushSubscriptionParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/registerNativePush",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RemoteAccessRegisterNativePushParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/removeNativePush",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "RemoteAccessRemoveNativePushParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "remoteAccess/activate",
    "mutation": {
      "domain": "remoteAccess",
      "kind": "op"
    },
    "opScope": {
      "domain": "remoteAccess",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "RemoteAccessActivateParams",
    "result": "JsonValue",
    "scope": {
      "key": "remoteAccess",
      "kind": "global"
    }
  },
  {
    "class": "C1",
    "method": "remoteAccess/state",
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
    "params": "RemoteAccessStateParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "pcAccess/readiness",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::pc_access::PcAccessReadinessParams",
    "result": "v2::pc_access::PcAccessReadiness",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "pcAccess/approve",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::pc_access::PcAccessApproveParams",
    "result": "v2::pc_access::PcAccessApproval",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "migrate/profile/status",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::migrate_profile::MigrateProfileStatusParams",
    "result": "v2::migrate_profile::MigrateProfileStatus",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "migrate/profile/adopt",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::migrate_profile::MigrateProfileAdoptParams",
    "result": "v2::migrate_profile::MigrateProfileAdopted",
    "scope": {
      "kind": "none"
    }
  }
] as const;
