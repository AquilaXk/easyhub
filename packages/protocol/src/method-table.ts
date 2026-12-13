// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import { threadClientMethods } from "./method-table/thread.ts";
import { agentClientMethods } from "./method-table/agent.ts";
import { configClientMethods } from "./method-table/config.ts";
import { channelsMediaClientMethods } from "./method-table/channels-media.ts";
import { accountClientMethods } from "./method-table/account.ts";
import { workspaceClientMethods } from "./method-table/workspace.ts";
import { gitClientMethods } from "./method-table/git.ts";
import { remoteClientMethods } from "./method-table/remote.ts";
import { desktopClientMethods } from "./method-table/desktop.ts";
import { clientNotifications, serverNotifications } from "./method-table/notifications.ts";
import { serverRequests } from "./method-table/server-requests.ts";

/** The method tables (same content as `schema/method_table.json`): per client
 * method its scope, class, mutation, opScope and origins, with wire field paths. */
export const methodTable = {
  clientMethods: [
    ...threadClientMethods,
    ...agentClientMethods,
    ...configClientMethods,
    ...channelsMediaClientMethods,
    ...accountClientMethods,
    ...workspaceClientMethods,
    ...gitClientMethods,
    ...remoteClientMethods,
    ...desktopClientMethods,
  ],
  clientNotifications,
  serverNotifications,
  serverRequests,
} as const;

export type MethodTable = typeof methodTable;
export type MethodSpec = MethodTable["clientMethods"][number];
