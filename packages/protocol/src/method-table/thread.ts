// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const threadClientMethods = [
  {
    "class": "C0",
    "method": "initialize",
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
    "params": "v1::InitializeParams",
    "result": "v1::InitializeResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C0",
    "method": "app/subscribe",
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
    "params": "v2::feed::AppSubscribeParams",
    "result": "v2::feed::AppSubscribeResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C0",
    "method": "feed/subscribe",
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
    "params": "v2::feed::FeedSubscribeParams",
    "result": "v2::feed::FeedSubscribeResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C0",
    "method": "feed/unsubscribe",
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
    "params": "v2::feed::FeedUnsubscribeParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C0",
    "method": "feed/heads",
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
    "params": "v2::feed::FeedHeadsParams",
    "result": "v2::feed::FeedHeadsResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C0",
    "method": "op/status",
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
    "params": "v2::op::OpStatusParams",
    "result": "v2::op::OpStatusResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "blob/read",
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
    "params": "v2::op::BlobReadParams",
    "result": "v2::op::BlobReadResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "blob/put",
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
    "params": "v2::op::BlobPutParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "digest",
      "kind": "keyed",
      "namespace": "blobUpload"
    }
  },
  {
    "class": "C1",
    "method": "model/list",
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
    "params": "ModelListParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "feedback/upload",
    "mutation": {
      "domain": "feedback",
      "kind": "op"
    },
    "opScope": {
      "domain": "feedback",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "FeedbackUploadParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "approval/provideSecret",
    "mutation": {
      "domain": "approval",
      "kind": "op"
    },
    "opScope": {
      "domain": "approval",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "v2::approval::ApprovalProvideSecretParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "channel/call",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "args.sessionId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "v2::domain::ChannelCallParams",
    "result": "JsonValue",
    "scope": {
      "kind": "channelCall"
    }
  },
  {
    "class": "C2",
    "method": "route/set",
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
    "params": "RouteSetParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "fast/set",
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
    "params": "FastSetParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrGlobal"
    }
  },
  {
    "class": "C2",
    "method": "thread/start",
    "mutation": {
      "domain": "core",
      "kind": "op"
    },
    "opScope": {
      "domain": "core",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadStartParams",
    "result": "v2::thread::ThreadStartResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C0",
    "method": "thread/resume",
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
    "params": "v2::thread::ThreadResumeParams",
    "result": "v2::thread::ThreadResumeResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C0",
    "method": "thread/unsubscribe",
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
    "params": "v2::thread::ThreadIdParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/list",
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
    "params": "v2::thread::ThreadListParams",
    "result": "v2::thread::ThreadListResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/read",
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
    "params": "v2::thread::ThreadReadParams",
    "result": "v2::thread::ThreadReadResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/turns/list",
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
    "params": "v2::thread::ThreadTurnsListParams",
    "result": "v2::thread::ThreadTurnsListResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/items/list",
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
    "params": "v2::thread::ThreadItemsListParams",
    "result": "v2::thread::ThreadItemsListResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/items/read",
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
    "params": "v2::thread::ThreadItemsReadParams",
    "result": "v2::thread::ThreadItemsReadResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/attachment/list",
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
    "params": "v2::thread::ThreadPageParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/modelMessages/list",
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
    "params": "v2::thread::ThreadModelMessagesListParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/finalAnswer/read",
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
    "params": "v2::thread::ThreadFinalAnswerReadParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "thread/readState/update",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadReadStateUpdateParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C3",
    "method": "thread/search",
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
    "params": "v2::thread::ThreadSearchParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "thread/name/set",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadNameSetParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/metadata/update",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadMetadataUpdateParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/archive",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadOpParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/unarchive",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadOpParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/delete",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadDeleteParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/fork",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadForkParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/continueInModel",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadContinueInModelParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C1",
    "method": "thread/window/set",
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
    "params": "v2::thread::ThreadWindowSetParams",
    "result": "v2::thread::ThreadWindowSetResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/rewindTargets/list",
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
    "params": "v2::thread::ThreadRewindTargetsListParams",
    "result": "v2::thread::ThreadRewindTargetsListResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "thread/rewind",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadRewindParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/clear",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadClearParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/compact/start",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadCompactStartParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/queue/delete",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadQueueDeleteParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/approval/answerNotification",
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
    "params": "v2::approval::ThreadApprovalAnswerNotificationParams",
    "result": "v2::approval::ThreadApprovalAnswerNotificationResponse",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/approval/answer",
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
    "params": "v2::approval::ThreadApprovalAnswerParams",
    "result": "v2::approval::ThreadApprovalAnswerResponse",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/goal/set",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadGoalSetParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/goal/clear",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadOpParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/goal/control",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadGoalControlParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/quotaResume/schedule",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadOpParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/quotaResume/cancel",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadOpParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/backgroundTerminals/terminate",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadBackgroundTerminalParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/backgroundTerminals/release",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadBackgroundTerminalParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "thread/backgroundTerminals/clean",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::ThreadOpParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "turn/start",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::TurnStartParams",
    "result": "v2::thread::TurnStartResponse",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C0",
    "method": "turn/interrupt",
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
    "params": "v2::thread::TurnInterruptParams",
    "result": "v2::thread::TurnInterruptResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C0",
    "method": "turn/steer",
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
    "params": "v2::thread::TurnSteerParams",
    "result": "v2::thread::TurnSteerResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "turn/takeover",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::TurnTakeoverParams",
    "result": "v2::thread::TurnTakeoverResponse",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C2",
    "method": "turn/retryFailed",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::thread::TurnRetryFailedParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C1",
    "method": "thread/contextStatus",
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
    "params": "ThreadContextStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "statusline/read",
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
    "params": "v2::statusline::StatuslineReadParams",
    "result": "v2::statusline::StatuslineReadResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/getSessionUsage",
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
    "params": "ThreadGetSessionUsageParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/getSessionWorktreeWork",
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
    "params": "ThreadGetSessionWorktreeWorkParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/inheritancePreflight",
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
    "params": "ThreadInheritancePreflightParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/listShellJobs",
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
    "params": "ThreadListShellJobsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/listStoppableShellJobs",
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
    "params": "ThreadListStoppableShellJobsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "thread/getBranchMenu",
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
    "params": "ThreadGetBranchMenuParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "thread/askSide",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadAskSideParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/cancelSide",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadCancelSideParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/agentControl",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadAgentControlParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/switchContext",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ThreadSwitchContextParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/setCwd",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ThreadSetCwdParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/setEffort",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadSetEffortParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/setToolMode",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadSetToolModeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/setWorkflow",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadSetWorkflowParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/setOrchestrationMode",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadSetOrchestrationModeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/setOutputStyle",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadSetOutputStyleParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/revertTurnReview",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadRevertTurnReviewParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/revertTurnReviewFile",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadRevertTurnReviewFileParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/revertTurnChanges",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadRevertTurnChangesParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/reapplyTurnChanges",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadReapplyTurnChangesParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/clearSessionChangeHistory",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadClearSessionChangeHistoryParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/stageAttachmentOriginal",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadStageAttachmentOriginalParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/resizeImage",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadResizeImageParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/imageRecovery",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadImageRecoveryParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/pushNotice",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ThreadPushNoticeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/setProgressHint",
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
    "params": "ThreadSetProgressHintParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/rememberPromptHistory",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "field": "threadId",
      "kind": "thread"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ThreadRememberPromptHistoryParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "thread"
    }
  },
  {
    "class": "C1",
    "method": "thread/restoreOlderTranscript",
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
    "params": "ThreadRestoreTranscriptParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "thread/restoreNewerTranscript",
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
    "params": "ThreadRestoreTranscriptParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "config/getSettingsSnapshot",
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
    "params": "ConfigGetSettingsSnapshotParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "key": "config",
      "kind": "threadOrSharedRead"
    }
  },
  {
    "class": "C2",
    "method": "thread/requestWorktree",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadRequestWorktreeParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/mergeWorkspace",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadMergeWorkspaceParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "thread/selectBranch",
    "mutation": {
      "domain": "thread",
      "kind": "op"
    },
    "opScope": {
      "domain": "thread",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ThreadSelectBranchParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  }
] as const;
