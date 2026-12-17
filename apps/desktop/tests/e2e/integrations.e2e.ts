// Group `integrations`: webhooks, remote access, browser, computer use and media generation. Rows are independent of
// each other; they only share the launch.
//
// All scaffolded (test.fixme, pattern in the comment): WH1, R1, BR1, CT1, IMG1.
// CT1 is tagged os-surface: the readiness API is checked here, the real OS permission prompts are a manual checklist.

import { test } from './fixtures/app';

test.describe.configure({ mode: 'serial' });

test.fixme('[WH1] Create a webhook and deliver to it', async () => {
  // pattern: openRailView('webhooks'); New webhook with slug 'functional-test-hook'; Save; read the shown URL;
  //   POST a JSON body to it from the test; expect the delivery to appear on the sidebar row.
  //   Record the field maxlength and helper text the dialog shows (the limits are product behaviour, assert them).
  // stubs: none. fixtures: webhook-receiver (for the outbound side of the delivery).
});

test.fixme('[R1] Remote access settings toggle', async () => {
  // pattern: click button[aria-label="Open settings"]; Connection; assert the off state; toggle on through a real click;
  //   page.evaluate(() => window.easyhubDesktop.getRemoteAccessInfo()) for off, on and the open dialog; restore off.
  //   With the relay URL set to off the row can only assert the observed state, never a working connection.
  // stubs: EASYHUB_RELAY_URL=off (the fixture sets it). fixtures: none.
});

test.fixme('[BR1] Browser Use opens a local page', async () => {
  // pattern: start the loopback page; Extensions -> Browser Use Install; open a session, toggle the browser dock; type the
  //   page URL in the Address bar, Enter; expect loopback.requests to contain '/' and the dock to show the page title.
  //   The page is a separate WebContents: read it through its own target, not through the outer page's locators.
  // stubs: none. fixtures: loopback-page.
});

test.fixme('[CT1] Computer Use installs and reports readiness', async () => {
  // pattern: Extensions -> Computer Use Install; wait for the settings flags computerInstalled and computerControl;
  //   page.evaluate(() => window.easyhubDesktop.computerReadiness()) must resolve with platform and permission fields.
  //   No agent-driven desktop action and no OS prompt click: those are the manual os-surface checklist.
  // stubs: none. fixtures: none.
});

test.fixme('[IMG1] Generate an image in Studio', async () => {
  // pattern: More -> Studio; read the generation model label; prompt 'A small red circle'; one Generate click;
  //   expect a result tile, or on provider refusal the exact provider text in the failed tile. No retry.
  // stubs: route the media provider to a local fixture server that returns canned-png. fixtures: canned-png.
});
