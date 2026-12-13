// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const desktopClientMethods = [
  {
    "class": "C1",
    "method": "desktop/link/resolve",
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
    "params": "DesktopLinkResolveParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "desktop/link/resolvePath",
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
    "params": "DesktopLinkResolvePathParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "desktop/attachment/resolve",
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
    "params": "DesktopAttachmentParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "desktop/attachment/stage",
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
    "params": "DesktopAttachmentParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "desktop/workflowConfig/read",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "DesktopWorkflowConfigReadParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "desktop/fonts/list",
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
    "params": "DesktopFontsListParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "desktop/localLink/open",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_residual_b::DesktopLocalLinkOpenParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "desktop/attachment/write",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_residual_b::DesktopAttachmentWriteParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "desktop/attachment/thumbnail",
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
    "params": "v2::desktop_residual_b::DesktopAttachmentThumbnailParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "desktop/launchVersion/record",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_residual_b::DesktopLaunchVersionRecordParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "desktop/launchVersion/acknowledge",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_residual_b::DesktopLaunchVersionAcknowledgeParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "desktop/modelBootstrap/read",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_residual_b::DesktopModelBootstrapReadParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "desktop/nativeToolCache/gc",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_residual_b::DesktopNativeToolCacheGcParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "desktop/userFile/write",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_residual_b::DesktopUserFileWriteParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "desktop/computer/inputAccess/request",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_residual_b::DesktopComputerInputAccessRequestParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "desktopPet/state/read",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_pet::DesktopPetStateReadParams",
    "result": "v2::desktop_pet::DesktopPetPrefs",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "desktopPet/state/write",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_pet::DesktopPetStateWriteParams",
    "result": "v2::desktop_pet::DesktopPetPrefs",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "desktopPet/placement/resolve",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_pet::DesktopPetPlacementResolveParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "browser/command",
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
    "params": "BrowserCommandParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "visualize/command",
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
    "params": "VisualizeCommandParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "computer/userControl",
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
    "params": "v2::host::ComputerUserControlParams",
    "result": "v2::host::ComputerUserControlResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "computer/bridge/run",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::host::ComputerBridgeRunParams",
    "result": "v2::host::ComputerBridgeRunResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "computer/bridge/abort",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::host::ComputerBridgeAbortParams",
    "result": "v2::host::ComputerBridgeAbortResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "browser/bridge/run",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::host::BrowserBridgeRunParams",
    "result": "v2::host::BrowserBridgeRunResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "browser/bridge/turn",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::host::BrowserBridgeTurnParams",
    "result": "v2::host::BrowserBridgeRunResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "browser/bridge/abort",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::host::BrowserBridgeAbortParams",
    "result": "v2::host::BrowserBridgeAbortResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "dev/computer/run",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::computer_host::DevComputerRunParams",
    "result": "v2::computer_host::DevComputerRunResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "notify/test",
    "mutation": {
      "domain": "notify",
      "kind": "op"
    },
    "opScope": {
      "domain": "notify",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "NotifyTestParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "notify/state",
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
    "params": "NotifyStateParams",
    "result": "NotifyStateResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "ui/settings/announce",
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
    "params": "v2::config::UiSettingsChangedParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "ui/providerModels/announce",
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
    "params": "v2::config::UiProviderModelsChangedParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "host/claim",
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
    "params": "v2::host::HostClaimParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "key": "host",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "host/state/set",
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
    "params": "v2::host::HostStateSetParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "key": "host",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "host/remoteTarget/set",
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
    "params": "v2::host::HostRemoteTargetSetParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "key": "host",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "host/humanOnly/begin",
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
    "params": "v2::host::HostHumanOnlyBeginParams",
    "result": "v2::host::HostHumanOnlyBeginResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "host/humanOnly/end",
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
    "params": "v2::host::HostHumanOnlyEndParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "takeover/ready",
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
    "params": "v2::takeover::TakeoverReadyParams",
    "result": "v2::takeover::TakeoverReadyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "takeover/state",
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
    "params": "v2::takeover_state::TakeoverStateParams",
    "result": "v2::takeover_state::TakeoverStateResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "test/browserEngine/run",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "BrowserEngineTestRunParams",
    "result": "BrowserEngineTestRunResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "browser/webrtcSignal",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "relay"
    ],
    "params": "v2::host::BrowserWebrtcSignalParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "browser/stream",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "relay"
    ],
    "params": "v2::host::BrowserStreamParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "browser/screenDisplays",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "relay"
    ],
    "params": "v2::host::ScreenDisplaysParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "modelProxy/run",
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
    "params": "v2::host::ModelProxyRunParams",
    "result": "v2::host::ModelProxyResult",
    "scope": {
      "kind": "none"
    }
  }
] as const;
