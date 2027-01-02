import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

test('ApprovalCard shows Bcc on mail cards, truncation notice for long text, free-text own words, and inline secret token', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['Element', 'Node', 'HTMLElement', 'HTMLButtonElement', 'HTMLInputElement', 'Event', 'KeyboardEvent'],
  });
  dom.window.Element.prototype.scrollIntoView = () => {};
  dom.window.document.hasFocus = () => true;
  const providedSecrets = [];
  dom.window.easyhubDesktop = {
    provideSecretInput: async (reqId, value) => {
      providedSecrets.push({ reqId, value });
      return true;
    },
  };

  const { ApprovalCard } = await import('./ApprovalCard.tsx');

  // 1) Mail card displays To, Cc, Bcc, Subject + payload truncation notice
  const decisions = [];
  await act(async () =>
    dom.root.render(
      React.createElement(ApprovalCard, {
        approval: {
          id: 'mail-1',
          kind: 'outbound',
          name: 'mcp__gmail__send',
          outbound: {
            category: 'email',
            target: 'alice@example.com',
            payload: 'Hello team',
            truncated: true,
            originalLength: 52_000,
            editable: ['body'],
            details: {
              to: 'alice@example.com',
              cc: 'bob@example.com',
              bcc: 'audit@example.com',
              subject: 'Weekly Update',
            },
          },
        },
        resolve: async (decision) => {
          decisions.push(decision);
          return true;
        },
      })
    )
  );

  const fieldTexts = [...dom.document.querySelectorAll('.approval-fields div')].map((el) => el.textContent.trim());
  assert.ok(
    fieldTexts.some((txt) => txt.includes('Bcc') && txt.includes('audit@example.com')),
    'Bcc field is displayed'
  );
  const truncNotice = dom.document.querySelector('[data-truncation-notice="true"]');
  assert.ok(truncNotice, 'truncation length notice is shown');
  assert.match(truncNotice.textContent, /10.*52000|52,000/);

  // 2) Free-text own words + inline secret token keep backward-compatible wire shape
  const longDetail = 'x'.repeat(4_500);
  await act(async () =>
    dom.root.render(
      React.createElement(ApprovalCard, {
        approval: {
          id: 'tool-2',
          kind: 'approval',
          name: 'shell',
          args: { command: longDetail },
          inlineSecret: { requestId: 'sec-inline-1', label: 'API token' },
        },
        resolve: async (decision) => {
          decisions.push(decision);
          return true;
        },
      })
    )
  );

  const detailTrunc = dom.document.querySelector('[data-truncation-notice="true"]');
  assert.ok(detailTrunc, 'oversized command detail shows truncation notice');
  const secretInput = dom.document.querySelector('[data-inline-secret-input="true"]');
  assert.ok(secretInput && secretInput.type === 'password', 'inline secret token input is masked');
  secretInput.value = 'tok_live_secret_123';

  const freeTextInput = dom.document.querySelector('[data-approval-free-text="true"]');
  assert.ok(freeTextInput, 'free-text own words input is rendered');
  await act(async () => {
    const nativeValueSetter = Object.getOwnPropertyDescriptor(dom.window.HTMLInputElement.prototype, 'value').set;
    nativeValueSetter.call(freeTextInput, 'Run in staging only');
    freeTextInput.dispatchEvent(new dom.window.Event('input', { bubbles: true }));
  });

  const allowBtn = [...dom.document.querySelectorAll('.approval-button')].find((btn) => btn.dataset.tone === 'primary');
  assert.ok(allowBtn, 'primary allow button present');
  await act(async () => allowBtn.click());
  assert.equal(providedSecrets.length, 1);
  assert.deepEqual(providedSecrets[0], { reqId: 'sec-inline-1', value: 'tok_live_secret_123' });
  assert.equal(decisions.at(-1).approved, true);
  assert.equal(decisions.at(-1).reason, 'Run in staging only');
});

test('QuestionCard fails closed on secret/password fields so secrets never leak into editedArgs; ApprovalCard clears inlineSecret on deny/unmount and prevents double-submit', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['Element', 'Node', 'HTMLElement', 'HTMLButtonElement', 'HTMLInputElement', 'Event', 'KeyboardEvent'],
  });
  dom.window.Element.prototype.scrollIntoView = () => {};
  dom.window.document.hasFocus = () => true;
  const { approvalFields } = await import('./question-card-logic.ts');

  // Secrets must NEVER enter QuestionCard formValues / editedArgs / transcript history.
  assert.equal(approvalFields({ fields: [{ name: 'api_token', label: 'API Token', type: 'secret' }] }), null);
  assert.equal(approvalFields({ fields: [{ name: 'pw', label: 'Password', type: 'password' }] }), null);

  // ApprovalCard inlineSecret: prevents double-submit while pending and clears input on deny & unmount.
  let resolveSecret;
  let secretCalls = 0;
  dom.window.easyhubDesktop = {
    provideSecretInput: () => {
      secretCalls += 1;
      return new Promise((resolve) => {
        resolveSecret = resolve;
      });
    },
  };
  const { ApprovalCard } = await import('./ApprovalCard.tsx');
  const decisions = [];
  await act(async () =>
    dom.root.render(
      React.createElement(ApprovalCard, {
        approval: {
          id: 'tool-sec-guard',
          kind: 'approval',
          name: 'shell',
          args: { command: 'deploy --prod' },
          inlineSecret: { requestId: 'sec-guard-1', label: 'Deploy token' },
        },
        resolve: async (decision) => {
          decisions.push(decision);
          return true;
        },
      })
    )
  );

  const secretInput = dom.document.querySelector('[data-inline-secret-input="true"]');
  assert.ok(secretInput);
  secretInput.value = 'tok_never_leak';
  const allowBtn = [...dom.document.querySelectorAll('.approval-button')].find((b) => b.dataset.tone === 'primary');
  assert.ok(allowBtn);
  await act(async () => {
    allowBtn.click();
    allowBtn.click();
  });
  assert.equal(secretCalls, 1, 'double-submit while provideSecret is pending must be ignored');
  await act(async () => {
    resolveSecret(true);
  });
  assert.equal(secretInput.value, '', 'inline secret cleared after submission');

  // Re-mount fresh card and verify Deny clears the uncontrolled secret input immediately.
  await act(async () =>
    dom.root.render(
      React.createElement(ApprovalCard, {
        key: 'deny-card',
        approval: {
          id: 'tool-sec-deny',
          kind: 'approval',
          name: 'shell',
          args: { command: 'deploy --staging' },
          inlineSecret: { requestId: 'sec-deny-1', label: 'Deploy token' },
        },
        resolve: async (decision) => {
          decisions.push(decision);
          return true;
        },
      })
    )
  );
  const denySecretInput = dom.document.querySelector('[data-inline-secret-input="true"]');
  denySecretInput.value = 'tok_clear_on_deny';
  const denyBtn = [...dom.document.querySelectorAll('.approval-button')].find((b) => b.dataset.deny === 'true');
  assert.ok(denyBtn);
  await act(async () => denyBtn.click());
  assert.equal(denySecretInput.value, '', 'inline secret cleared on Deny');
});

test('Storage cleanup Shift-uncheck range fix unchecks inclusive range between anchor and target', async () => {
  const { applyStorageSelectionToggle } = await import('./settings/storage-model.ts');
  const order = ['caches', 'checkpoints', 'worktrees', 'media', 'conversations'];

  // Select caches (anchor = caches)
  let state = { selected: new Set(), anchorId: null };
  state = applyStorageSelectionToggle(order, state, 'caches', false);
  assert.deepEqual([...state.selected], ['caches']);

  // Shift+click media -> checks caches..media
  state = applyStorageSelectionToggle(order, state, 'media', true);
  assert.deepEqual([...state.selected].sort(), ['caches', 'checkpoints', 'media', 'worktrees']);

  // Click checkpoints (uncheck, anchor = checkpoints) -> then recheck checkpoints (anchor = checkpoints)
  state = applyStorageSelectionToggle(order, state, 'checkpoints', false);
  state = applyStorageSelectionToggle(order, state, 'checkpoints', false);
  assert.equal(state.anchorId, 'checkpoints');

  // Shift+click media (which is ALREADY checked) -> MUST UNCHECK checkpoints, worktrees, media!
  state = applyStorageSelectionToggle(order, state, 'media', true);
  assert.deepEqual([...state.selected], ['caches']);
});

test('Safe reload-free save suppresses self-save disk watch echoes while external mtime changes trigger', async () => {
  const { shouldIgnoreSelfSaveWatchEvent } = await import('./editor-pane-session-disk-watch.ts');

  // While save is in flight: always ignore
  assert.equal(
    shouldIgnoreSelfSaveWatchEvent({
      saving: true,
      lastSelfSaveAt: 0,
      now: 10_000,
      infoMtimeMs: 10_005,
      savedMtimeMs: 9_000,
    }),
    true
  );

  // Immediately after self-save within grace window with slight filesystem mtime jitter: ignore
  assert.equal(
    shouldIgnoreSelfSaveWatchEvent({
      saving: false,
      lastSelfSaveAt: 10_000,
      now: 10_250,
      infoMtimeMs: 10_500,
      savedMtimeMs: 10_000,
    }),
    true
  );

  // External change well after self-save grace window: do NOT ignore
  assert.equal(
    shouldIgnoreSelfSaveWatchEvent({
      saving: false,
      lastSelfSaveAt: 10_000,
      now: 15_000,
      infoMtimeMs: 14_900,
      savedMtimeMs: 10_000,
    }),
    false
  );
});

test('Side-panel focus guard protects active composer and restores user-clicked side-panel focus', async (t) => {
  const dom = installTestDom(t, { rootId: 'root', expose: ['Element', 'HTMLElement', 'Node'] });
  const { shouldSidePanelClaimFocus } = await import('./surface-input-focus.ts');
  const { resolveSidePanelReturnFocus } = await import('./browser-dialog-focus.ts');

  const form = dom.document.createElement('form');
  form.className = 'composer';
  const textarea = dom.document.createElement('textarea');
  form.appendChild(textarea);

  const panel = dom.document.createElement('div');
  panel.className = 'browser-pane';
  const surface = dom.document.createElement('div');
  surface.setAttribute('data-browser-surface', 'true');
  surface.tabIndex = 0;
  panel.appendChild(surface);
  dom.document.body.append(form, panel);

  // Non-user-initiated side-panel event NEVER steals focus from composer
  assert.equal(
    shouldSidePanelClaimFocus({ activeElement: textarea, userInitiated: false, wasUserFocusedPanel: true }),
    false
  );
  // Explicit user click claims focus
  assert.equal(
    shouldSidePanelClaimFocus({ activeElement: textarea, userInitiated: true, wasUserFocusedPanel: false }),
    true
  );
  // After reload, detached returnFocus falls back cleanly to connected side-panel surface
  const detachedBtn = dom.document.createElement('button');
  assert.equal(resolveSidePanelReturnFocus(detachedBtn, panel), surface);
});

test('Detached terminal windows inherit originating CWD in URL and main manager record', async () => {
  const { buildDetachedWindowUrl, readDetachedWindowCwd } = await import('./detached-window-client.ts');
  const url = buildDetachedWindowUrl('http://localhost:5173/', {
    kind: 'terminal',
    targetId: 'term-42',
    title: 'Terminal',
    terminalId: 'term-42',
    cwd: '/tmp/workspace/demo',
  });
  assert.equal(readDetachedWindowCwd(url), '/tmp/workspace/demo');

  const { DetachedWindowManager } = await import('../main/detached-windows.ts');
  const manager = new DetachedWindowManager({
    screen: {
      getDisplayMatching: () => ({ workArea: { x: 0, y: 0, width: 1440, height: 900 } }),
      getPrimaryDisplay: () => ({ workArea: { x: 0, y: 0, width: 1440, height: 900 } }),
    },
    createWindow: () => ({
      id: 7,
      isDestroyed: () => false,
      focus: () => {},
      close: () => {},
      once: () => {},
    }),
  });
  const record = manager.open({ kind: 'terminal', targetId: 'term-42', cwd: '/tmp/workspace/demo' });
  assert.equal(record.cwd, '/tmp/workspace/demo');
});

test('Visualize tall-image panel-width detection and PC dropdown 144px min-width constant', async () => {
  const { isTallImageForPanel } = await import('./visualize-zoom.ts');
  const { PC_DROPDOWN_MIN_WIDTH } = await import('./OpenSelect.tsx');

  // Tall screenshot (800x2600) in a 600x700 panel -> true (fit panel width)
  assert.equal(isTallImageForPanel(800, 2600, 600, 700), true);
  // Wide landscape photo (1600x900) in a 600x700 panel -> false
  assert.equal(isTallImageForPanel(1600, 900, 600, 700), false);
  // PC dropdown minimum width is 144px
  assert.equal(PC_DROPDOWN_MIN_WIDTH, 144);
});

test('Touch tap-vs-scroll guard blocks stray clicks after drag and blocks hover-only controls', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['Element', 'Node', 'HTMLElement', 'MouseEvent', 'Event'],
  });
  const { installTouchGestures } = await import('./touch-gestures.ts');
  const cleanup = installTouchGestures(dom.window, 500);
  t.after(cleanup);

  let rowClicked = 0;
  const row = dom.document.createElement('button');
  row.addEventListener('click', () => {
    rowClicked += 1;
  });
  const hoverBtn = dom.document.createElement('button');
  hoverBtn.setAttribute('data-hover-only', 'true');
  let hoverClicked = 0;
  hoverBtn.addEventListener('click', () => {
    hoverClicked += 1;
  });
  dom.document.body.append(row, hoverBtn);

  // 1) Drag past slop -> synthetic click must be swallowed
  const down = new dom.window.Event('pointerdown', { bubbles: true, cancelable: true });
  Object.assign(down, { pointerType: 'touch', pointerId: 1, isPrimary: true, clientX: 10, clientY: 10 });
  row.dispatchEvent(down);
  const move = new dom.window.Event('pointermove', { bubbles: true });
  Object.assign(move, { pointerType: 'touch', pointerId: 1, clientX: 10, clientY: 60 });
  row.dispatchEvent(move);
  const up = new dom.window.Event('pointerup', { bubbles: true });
  Object.assign(up, { pointerType: 'touch', pointerId: 1, clientX: 10, clientY: 60 });
  row.dispatchEvent(up);
  const click = new dom.window.MouseEvent('click', { bubbles: true, cancelable: true, clientX: 10, clientY: 60 });
  row.dispatchEvent(click);
  assert.equal(rowClicked, 0, 'scroll drag must not trigger tap click');

  // 2) Tap on hover-only control -> swallowed
  const down2 = new dom.window.Event('pointerdown', { bubbles: true, cancelable: true });
  Object.assign(down2, { pointerType: 'touch', pointerId: 2, isPrimary: true, clientX: 20, clientY: 20 });
  hoverBtn.dispatchEvent(down2);
  const up2 = new dom.window.Event('pointerup', { bubbles: true });
  Object.assign(up2, { pointerType: 'touch', pointerId: 2, clientX: 20, clientY: 20 });
  hoverBtn.dispatchEvent(up2);
  const click2 = new dom.window.MouseEvent('click', { bubbles: true, cancelable: true, clientX: 20, clientY: 20 });
  hoverBtn.dispatchEvent(click2);
  assert.equal(hoverClicked, 0, 'hover-only control must not capture finger tap');
});

test('DamagedSessionBanner detects damaged snapshot and invokes Repair and Fork callbacks', async (t) => {
  const dom = installTestDom(t, {
    rootId: 'root',
    expose: ['Element', 'Node', 'HTMLElement', 'HTMLButtonElement', 'Event'],
  });
  const { DamagedSessionBanner, resolveDamagedSessionState } = await import('./DamagedSessionBanner.tsx');

  assert.equal(resolveDamagedSessionState({ sessionId: 's1' }), null);
  const info = resolveDamagedSessionState({ sessionId: 's1', damaged: true, damageReason: 'Corrupt log tail' });
  assert.deepEqual(info, { damaged: true, reason: 'Corrupt log tail' });

  const calls = [];
  await act(async () =>
    dom.root.render(
      React.createElement(DamagedSessionBanner, {
        sessionId: 's1',
        reason: info.reason,
        onRepair: async (id) => {
          calls.push(`repair:${id}`);
        },
        onFork: async (id) => {
          calls.push(`fork:${id}`);
        },
      })
    )
  );

  const repairBtn = dom.document.querySelector('[data-damaged-action="repair"]');
  const forkBtn = dom.document.querySelector('[data-damaged-action="fork"]');
  assert.ok(repairBtn && forkBtn);
  await act(async () => repairBtn.click());
  await act(async () => forkBtn.click());
  assert.deepEqual(calls, ['repair:s1', 'fork:s1']);
});
