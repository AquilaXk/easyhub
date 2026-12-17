// Group `sessions`: session create, switch, delete, chat turn and goal. Every row needs a model provider. Instead of a
// real account, each row points a custom provider at scripts/fake-openai-compat-server.mjs (loopback, canned replies),
// so the rows run the same on any machine and never spend quota.
//
// All scaffolded (test.fixme, pattern in the comment): S1, S2, S3, C1, GS1. Rows share state in this order:
// S1 creates session A, S2 adds session B and switches, S3 deletes B, C1 sends one more turn, GS1 starts a goal.

import { test } from './fixtures/app';

test.describe.configure({ mode: 'serial' });

test.fixme('[S1] Create a session and get a reply', async () => {
  // pattern: start the fake provider (port 0); add it as a custom provider through window.easyhubDesktop settings;
  //   click button.session-panel-action.session-new-task; open the model picker (.model-option-row / [role=option]),
  //   choose the fake model; type 'Reply with the word OK and nothing else.'; Send; expect the reply row to contain OK.
  // stubs: custom provider at http://127.0.0.1:<port>/v1. fixtures: fake-provider.
});

test.fixme('[S2] Switch between two sessions', async () => {
  // pattern: second New task with the same model and prompt 'Reply with OK.'; click the two .session-row entries in turn;
  //   expect the transcript to follow the clicked row (assert on the prompt text, not on timing).
  // stubs: as S1. fixtures: fake-provider.
});

test.fixme('[S3] Delete a session from its context menu', async () => {
  // pattern: page.locator('.session-row').filter({ hasText: <B prompt> }).click({ button: 'right' }); menuitem Delete;
  //   click the inline confirm; expect row B gone and row A still present.
  // stubs: none. fixtures: none.
});

test.fixme('[C1] Chat turn replies in an existing session', async () => {
  // pattern: select session A; send 'Reply with OK.'; expect a new reply row containing OK.
  // stubs: as S1. fixtures: fake-provider.
});

test.fixme('[GS1] Set a goal on a new task', async () => {
  // pattern: New task with the fake model; composer Add menu -> 'Set a goal'; fill 'Smoke test goal'; 'Start goal';
  //   expect the goal island visible and its details to show the objective; stop generation after the assertion.
  // stubs: as S1. fixtures: fake-provider.
});
