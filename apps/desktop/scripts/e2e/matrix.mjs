// The 27-row functional matrix, one entry per row, in run order.
//
// This file is the only place that says which rows exist, which Playwright group file holds them, and whether a row
// is implemented. `driver.mjs --list` prints it, `matrix.test.mjs` checks every entry against the spec files in
// tests/e2e, and a row marked `scaffold` must be a `test.fixme` there (and the reverse).
//
// A group is one Electron launch with one temporary user-data directory: rows that share state run in order inside it,
// and `playwright test --shard` only ever splits whole groups.

/** @typedef {'migrated' | 'scaffold'} RowState */
/**
 * @typedef {object} MatrixRow
 * @property {string} id
 * @property {string} title
 * @property {string} group
 * @property {RowState} state
 * @property {string[]} tags `model`: needs a model provider; `os-surface`: the real OS picker or another program's window is the point.
 * @property {string} pattern how the row is driven
 * @property {string[]} stubs main-process or network stubs the row needs
 * @property {string[]} fixtures names from fixtures.mjs
 */

/** @type {Record<string, { spec: string, summary: string }>} */
export const GROUPS = {
  shell: { spec: 'shell.e2e.ts', summary: 'launch, empty state, workflow panel and settings; no model, no workspace' },
  sessions: {
    spec: 'sessions.e2e.ts',
    summary: 'session create, switch, delete, chat turn and goal; needs a model provider',
  },
  bots: {
    spec: 'bots.e2e.ts',
    summary: 'bots, group room and schedules; later rows reuse the bots made by earlier ones',
  },
  workspace: {
    spec: 'workspace.e2e.ts',
    summary: 'editor, terminal, git, GitHub status and Office/PDF in one project folder',
  },
  integrations: {
    spec: 'integrations.e2e.ts',
    summary: 'webhooks, remote access, browser, computer use and media generation',
  },
  persistence: { spec: 'persistence.e2e.ts', summary: 'quit and relaunch on the same profile' },
};

/** @type {readonly MatrixRow[]} */
export const MATRIX = [
  {
    id: 'B1',
    title: 'App launches into an isolated profile',
    group: 'shell',
    state: 'migrated',
    tags: [],
    pattern: 'launch fixture; wait for the shell; main-process evaluate() reads userData and isPackaged',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'A1',
    title: 'Empty state shows the watermark logo and no sessions',
    group: 'shell',
    state: 'migrated',
    tags: [],
    pattern: 'renderer evaluate() of .welcome-logo size, opacity, viewBox and path count; zero .session-row',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'S1',
    title: 'Create a session and get a reply',
    group: 'sessions',
    state: 'migrated',
    tags: ['model'],
    pattern: 'New task, pick the fake provider model, send, wait for the reply row',
    stubs: ['custom provider pointed at the fake OpenAI-compatible server'],
    fixtures: ['fake-provider'],
  },
  {
    id: 'S2',
    title: 'Switch between two sessions',
    group: 'sessions',
    state: 'migrated',
    tags: ['model'],
    pattern: 'second session, click the rows in turn, assert the transcript follows',
    stubs: ['custom provider pointed at the fake OpenAI-compatible server'],
    fixtures: ['fake-provider'],
  },
  {
    id: 'S3',
    title: 'Delete a session from its context menu',
    group: 'sessions',
    state: 'migrated',
    tags: ['model'],
    pattern: 'right-click the row, Delete, confirm inline, assert the other session stays',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'W1',
    title: 'Workflow panel lists the work rules',
    group: 'shell',
    state: 'migrated',
    tags: [],
    pattern: 'open the Workflow rail view; web-first assertions on the sidebar text',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'W2',
    title: 'Workflow panel lists the lead agent',
    group: 'shell',
    state: 'migrated',
    tags: [],
    pattern: 'same panel as W1; scroll the Edit Lead button into view',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'W3',
    title: 'Workflow panel lists the built-in agents',
    group: 'shell',
    state: 'migrated',
    tags: [],
    pattern: 'same panel as W1; Web Search, Explore and Maintainer rows',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'W4',
    title: 'Workflow panel lists the agent roster',
    group: 'shell',
    state: 'migrated',
    tags: [],
    pattern: 'same panel as W1; Worker, Heavy Worker, Reviewer, Advisor and Security rows',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'C1',
    title: 'Chat turn replies in an existing session',
    group: 'sessions',
    state: 'migrated',
    tags: ['model'],
    pattern: 'reuse the S2 session; one more prompt, assert the reply text',
    stubs: ['custom provider pointed at the fake OpenAI-compatible server'],
    fixtures: ['fake-provider'],
  },
  {
    id: 'SW1',
    title: 'Create a group room with two bots',
    group: 'bots',
    state: 'migrated',
    tags: [],
    pattern: 'New group room, name it, invite both bots from SW2, Create, assert the room row and the room body',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'SW2',
    title: 'Add the representative bot and a second bot',
    group: 'bots',
    state: 'migrated',
    tags: [],
    pattern:
      'Create representative bot on the fake model, then + / New bot on the fake model; assert both rows in the Bots view',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'SW3',
    title: 'Open a bot profile',
    group: 'bots',
    state: 'migrated',
    tags: [],
    pattern:
      'click the Tester Bot row from SW2; assert the profile and conversation render with the bot name and no error',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'E1',
    title: 'Edit a Markdown file in the editor and save it',
    group: 'workspace',
    state: 'migrated',
    tags: [],
    pattern:
      'stubbed folder picker adds the project; palette opens the file; Monaco typing; palette Save; read the file from disk',
    stubs: ['dialog.showOpenDialog returns the workspace folder'],
    fixtures: ['workspace-git'],
  },
  {
    id: 'T1',
    title: 'Open a terminal and run a command',
    group: 'workspace',
    state: 'migrated',
    tags: [],
    pattern: 'no-model bot home session; palette Create New Terminal; type echo; read the terminal data feed',
    stubs: [],
    fixtures: ['workspace-git'],
  },
  {
    id: 'G1',
    title: 'Review a change in source control and commit it',
    group: 'workspace',
    state: 'migrated',
    tags: [],
    pattern: 'Source Control view; Open changes; fill the commit summary; assert git log in the fixture repo',
    stubs: [],
    fixtures: ['workspace-git'],
  },
  {
    id: 'GH1',
    title: 'GitHub integration reports its sign-in state',
    group: 'workspace',
    state: 'migrated',
    tags: [],
    pattern: 'Extensions, Git and GitHub; compare the dialog to the gh stub auth status; never sign in',
    stubs: ['gh executable on PATH replaced by a fixture script'],
    fixtures: [],
  },
  {
    id: 'GS1',
    title: 'Set a goal on a new task',
    group: 'sessions',
    state: 'migrated',
    tags: ['model'],
    pattern: 'Add menu, Set a goal, Start goal; assert the goal island and its objective',
    stubs: ['custom provider pointed at the fake OpenAI-compatible server'],
    fixtures: ['fake-provider'],
  },
  {
    id: 'SCH1',
    title: 'Create a schedule',
    group: 'bots',
    state: 'migrated',
    tags: [],
    pattern:
      'Schedules, New schedule with the SW2 representative bot and instructions, Save; assert the row and the closed dialog',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'WH1',
    title: 'Create a webhook and deliver to it',
    group: 'integrations',
    state: 'migrated',
    tags: [],
    pattern:
      'Webhooks, New webhook, Save; assert name maxlength/helper and relay-off URL placeholder; signed POST to the local listener; assert the sidebar event',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'R1',
    title: 'Remote access settings toggle',
    group: 'integrations',
    state: 'migrated',
    tags: [],
    pattern:
      'Settings, Connection; real clicks off/on/off; observe getRemoteAccessInfo() (null while relay off, disabled descriptor when off) and the waiting pairing dialog',
    stubs: ['EASYHUB_RELAY_URL=off'],
    fixtures: [],
  },
  {
    id: 'BR1',
    title: 'Browser Use opens a local page',
    group: 'integrations',
    state: 'migrated',
    tags: [],
    pattern:
      'Extensions, Browser Use Install; new session; browser dock toggle; type the loopback URL; assert the request, the guest WebContents title and the dock tab title',
    stubs: [],
    fixtures: ['loopback-page'],
  },
  {
    id: 'CT1',
    title: 'Computer Use installs and reports readiness',
    group: 'integrations',
    state: 'migrated',
    tags: ['os-surface'],
    pattern:
      'Extensions, Computer Use Install; wait for computerInstalled/computerControl; read computerReadiness() fields; no agent-driven desktop action',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'O1',
    title: 'Open a PDF and an Office file',
    group: 'workspace',
    state: 'migrated',
    tags: ['os-surface'],
    pattern: 'quick open canned PDF (page viewer) and docx (preview or state notice); Office rendering is manual',
    stubs: [],
    fixtures: ['canned-pdf', 'canned-docx'],
  },
  {
    id: 'IMG1',
    title: 'Generate an image in Studio',
    group: 'integrations',
    state: 'migrated',
    tags: ['model'],
    pattern:
      'More, Studio; read the generation model label; prompt A small red circle; one Generate click; assert a result tile',
    stubs: ['custom provider with media pointed at the fake server, whose Images routes return a canned PNG'],
    fixtures: ['fake-provider', 'canned-png'],
  },
  {
    id: 'SET1',
    title: 'Auto-archive setting persists 14 days',
    group: 'shell',
    state: 'migrated',
    tags: [],
    pattern: 'Settings, General; pick 14 days; readSettings().sessionAutoArchiveDays equals 14',
    stubs: [],
    fixtures: [],
  },
  {
    id: 'P1',
    title: 'State survives quit and relaunch',
    group: 'persistence',
    state: 'migrated',
    tags: [],
    pattern:
      'set localStorage theme and language and setSessionRetention sessionAutoArchiveDays 14; quit via the bridge; relaunch on the same user-data directory and env; assert them again',
    stubs: [],
    fixtures: [],
  },
];

export const ROW_IDS = MATRIX.map((row) => row.id);

export function rowById(id) {
  const row = MATRIX.find((candidate) => candidate.id.toLowerCase() === String(id).toLowerCase());
  if (!row) throw new Error(`unknown row id: ${id} (known: ${ROW_IDS.join(', ')})`);
  return row;
}

export function rowsOfGroup(group) {
  return MATRIX.filter((row) => row.group === group);
}
