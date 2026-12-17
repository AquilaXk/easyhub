// Group `bots`: bots, a group room and a schedule. SW2 makes the bots, the rest reuse them, so the order matters:
// SW2, SW3, SW1, SCH1 by data (the matrix keeps the original run order SW1, SW2, SW3, SCH1; when migrating, run SW2 first).
//
// All scaffolded (test.fixme, pattern in the comment): SW1, SW2, SW3, SCH1.

import { test } from './fixtures/app';

test.describe.configure({ mode: 'serial' });

test.fixme('[SW1] Create a group room with two bots', async () => {
  // pattern: openRailView('agents'); New group room; name 'Test Room'; invite both bots from SW2; Create;
  //   expect the room row and the room body to name both bots. With no model provider a bot dialog may demand a model:
  //   use the fake provider model of the sessions group or assert the exact validation message.
  // stubs: none. fixtures: none.
});

test.fixme('[SW2] Add the representative bot and a second bot', async () => {
  // pattern: openRailView('agents'); button[aria-label="Create representative bot"]; Create in the [role=dialog];
  //   then the + menu -> New bot named 'Tester Bot'; expect both rows ('.agent-chat-row') in the Bots view.
  // stubs: none. fixtures: none.
});

test.fixme('[SW3] Open a bot profile', async () => {
  // pattern: click the 'Tester Bot' row button inside '.agent-chat-row'; expect the profile and the main pane to render
  //   with the bot name and no error dialog.
  // stubs: none. fixtures: none.
});

test.fixme('[SCH1] Create a schedule', async () => {
  // pattern: openRailView('schedules'); New schedule with the SW2 representative bot and the instructions
  //   'Functional daily test'; Save; expect the schedule row in the sidebar and the dialog closed.
  // stubs: none. fixtures: none.
});
