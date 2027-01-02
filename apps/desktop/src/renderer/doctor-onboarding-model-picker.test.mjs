import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { installTestDom } from './test-support/test-dom.mjs';

import {
  DOCTOR_OVERLAY_Z_INDEX,
  DoctorBody,
  DoctorOverlay,
  doctorCheckDisplayName,
  doctorReport,
} from './command-surface-doctor.tsx';
import { OPEN_DOCTOR_EVENT, requestOpenDoctor } from './command-surface-doctor-event.ts';
import { ANTIGRAVITY_ACP_COMMAND, OnboardingWizard, orderOnboardingOAuthSlots } from './settings/OnboardingWizard.tsx';
import { START_INTERACTIVE_TOUR_EVENT, StarterTour } from './StarterTour.tsx';
import { OPEN_MODEL_PICKER_EVENT, isModelSelectionEmpty, requestOpenModelPickerOnEmpty } from './model-picker-event.ts';
import { ComposerModelControls } from './ComposerFooter.tsx';
import { resetSidebarReferenceCache, updateSidebarReference } from './sidebar-reference-cache.ts';

test('Doctor smart checks suppress unused local model warnings and unconfigured sign-in prompts', () => {
  const rawReport = {
    summary: { ok: 1, warn: 3, fail: 1 },
    checks: [
      { id: 'easyhub', label: 'easyhub', level: 'ok', detail: 'v0.2.0' },
      {
        id: 'localProvider',
        label: 'localProvider',
        level: 'warn',
        detail: 'No local runtime model installed',
      },
      {
        id: 'provider:openai-oauth',
        label: 'openai-oauth',
        provider: 'openai-oauth',
        level: 'warn',
        detail: 'Not signed in',
        authState: 'unconfigured',
      },
      {
        id: 'provider:anthropic-oauth',
        label: 'anthropic-oauth',
        provider: 'anthropic-oauth',
        level: 'fail',
        detail: 'Session expired',
        reauthRequired: true,
      },
      {
        id: 'acp-antigravity',
        label: 'acp-antigravity',
        level: 'warn',
        detail: 'Sign in required',
        previouslyAuthenticated: false,
      },
    ],
  };

  // When NO conversation uses a local model, missing local model warning is silenced to ok.
  const withoutLocal = doctorReport(rawReport, {
    hasLocalModelConversation: false,
    previouslySignedInProviders: ['anthropic-oauth'],
  });
  assert.equal(withoutLocal.summary.fail, 1);
  assert.equal(withoutLocal.summary.warn, 0);
  assert.equal(withoutLocal.summary.ok, 4);
  const expiredCheck = withoutLocal.checks.find((c) => c.id === 'provider:anthropic-oauth');
  assert.equal(expiredCheck.level, 'fail');
  const localCheck = withoutLocal.checks.find((c) => c.id === 'localProvider');
  assert.equal(localCheck.level, 'ok');
  const unconfiguredOpenAi = withoutLocal.checks.find((c) => c.id === 'provider:openai-oauth');
  assert.equal(unconfiguredOpenAi.level, 'ok');

  // When at least one conversation DOES use a local model, the local warning stays active.
  const withLocal = doctorReport(rawReport, {
    hasLocalModelConversation: true,
    previouslySignedInProviders: ['anthropic-oauth'],
  });
  assert.equal(withLocal.checks.find((c) => c.id === 'localProvider').level, 'warn');
  assert.equal(withLocal.summary.warn, 1);
});

const DOM_EXPOSE = [
  'HTMLElement',
  'HTMLInputElement',
  'Node',
  'Element',
  'Event',
  'CustomEvent',
  'MutationObserver',
  'KeyboardEvent',
  'navigator',
];

test('Doctor names services clearly, stacks cleanly over Settings, and runs one-click fixes', async () => {
  assert.equal(doctorCheckDisplayName({ id: 'acp-antigravity', label: 'acp-antigravity' }), 'Antigravity ACP');
  assert.equal(
    doctorCheckDisplayName({ id: 'local_runtime_check', label: 'local_runtime_check' }),
    'Local Runtime Check'
  );
  assert.equal(
    doctorCheckDisplayName({
      id: 'provider:anthropic-oauth',
      label: 'provider:anthropic-oauth',
      providerId: 'anthropic-oauth',
    }),
    'Anthropic OAuth'
  );

  const { dom, restore } = installTestDom(null, {
    jsdom: { url: 'https://easyhub.test/', pretendToBeVisual: true },
    expose: DOM_EXPOSE,
  });
  const container = dom.window.document.getElementById('root');
  const root = createRoot(container);
  try {
    let doctorEventDetail = null;
    dom.window.addEventListener(OPEN_DOCTOR_EVENT, (event) => {
      doctorEventDetail = event.detail;
    });
    requestOpenDoctor({ overSettings: true });
    assert.deepEqual(doctorEventDetail, { overSettings: true });

    let closed = 0;
    let reruns = 0;
    const fixed = [];
    const openedSettings = [];
    const value = {
      checks: [
        {
          id: 'provider:anthropic-oauth',
          provider: 'anthropic-oauth',
          level: 'fail',
          detail: 'Token expired',
          reauthRequired: true,
        },
        {
          id: 'mcp',
          level: 'fail',
          detail: 'Server disconnected',
          fix: { capability: 'reconnectMcp', args: ['github'], label: 'Reconnect' },
        },
      ],
    };

    await act(async () => {
      root.render(
        React.createElement(DoctorOverlay, {
          open: true,
          value,
          running: false,
          onRerun: () => {
            reruns += 1;
          },
          onOpenSettings: (section) => openedSettings.push(section),
          onRunFix: async (cap, args) => {
            fixed.push([cap, args]);
          },
          onClose: () => {
            closed += 1;
          },
        })
      );
    });

    const overlay = dom.window.document.querySelector('[data-doctor-overlay="true"]');
    assert.ok(overlay, 'DoctorOverlay portals with data-doctor-overlay');
    assert.equal(overlay.style.zIndex, DOCTOR_OVERLAY_Z_INDEX);

    const fixButtons = [...overlay.querySelectorAll('.doctor-check-fix')];
    assert.equal(fixButtons.length, 2);
    assert.equal(fixButtons[0].textContent, 'Sign in again');
    assert.equal(fixButtons[1].textContent, 'Reconnect');

    await act(async () => {
      fixButtons[0].click();
    });
    assert.deepEqual(openedSettings, ['providers']);

    await act(async () => {
      fixButtons[1].click();
    });
    assert.deepEqual(fixed, [['reconnectMcp', ['github']]]);
    assert.equal(reruns, 1);

    await act(async () => {
      dom.window.dispatchEvent(new dom.window.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    });
    assert.equal(closed, 1);

    // DoctorBody also elevates an enclosing .easyhub-settings-layer above Settings.
    const hostLayer = dom.window.document.createElement('div');
    hostLayer.className = 'easyhub-settings-layer';
    dom.window.document.body.appendChild(hostLayer);
    const bodyRoot = createRoot(hostLayer);
    await act(async () => {
      bodyRoot.render(React.createElement(DoctorBody, { value, running: false, onRerun: () => {} }));
    });
    assert.equal(hostLayer.getAttribute('data-doctor-overlay'), 'true');
    assert.equal(hostLayer.style.zIndex, DOCTOR_OVERLAY_Z_INDEX);
    await act(async () => bodyRoot.unmount());
    assert.equal(hostLayer.hasAttribute('data-doctor-overlay'), false);
  } finally {
    await act(async () => root.unmount());
    restore();
  }
});

test('5-step onboarding places Antigravity ACP (agy acp ONLY, never antigravity-oauth) in the 3rd slot with 1-click actions and tour handoff', async () => {
  const ordered = orderOnboardingOAuthSlots([
    { id: 'openai-oauth', name: 'ChatGPT' },
    { id: 'anthropic-oauth', name: 'Claude' },
    { id: 'antigravity-oauth', name: 'Forbidden OAuth' },
    { id: 'xai-oauth', name: 'Grok' },
  ]);
  assert.equal(ordered.length, 4);
  assert.equal(ordered[0].kind, 'oauth');
  assert.equal(ordered[1].kind, 'oauth');
  assert.equal(ordered[2].kind, 'antigravity-acp', 'Antigravity ACP sits in the 3rd slot (index 2)');
  assert.equal(ordered[3].kind, 'oauth');
  assert.ok(
    ordered.every((slot) => slot.kind !== 'oauth' || slot.provider.id !== 'antigravity-oauth'),
    'antigravity-oauth must NEVER appear'
  );

  const { dom, restore } = installTestDom(null, {
    jsdom: { url: 'https://easyhub.test/', pretendToBeVisual: true },
    expose: DOM_EXPOSE,
  });
  const container = dom.window.document.getElementById('root');
  const root = createRoot(container);
  try {
    dom.window.localStorage.setItem('easyhub.onboarding.step', '2');
    const calls = [];
    let acpState = { enabled: false, agents: [] };
    const api = {
      readCapabilities: async (requests) =>
        requests.map(({ capability }) => ({
          ok: true,
          value:
            capability === 'getProviderSetup'
              ? {
                  oauth: [
                    { id: 'openai-oauth', name: 'ChatGPT', authenticated: false },
                    { id: 'anthropic-oauth', name: 'Claude', authenticated: false },
                    { id: 'antigravity-oauth', name: 'Bad Antigravity OAuth', authenticated: false },
                  ],
                  api: [],
                  acpAgents: acpState,
                }
              : { title: 'QA', language: 'system', languages: [], experienceLevels: [] },
        })),
      invokeCapability: async (request) => {
        calls.push(request);
        if (request.capability === 'setBuiltinToolEnabled' && request.args?.[0] === 'acpAgents') {
          acpState = {
            enabled: true,
            agents: [
              {
                id: 'antigravity',
                label: 'Antigravity ACP',
                provider: 'acp-antigravity',
                state: 'notInstalled',
                canInstall: true,
                canSignIn: true,
                command: 'agy',
              },
            ],
          };
        } else if (request.capability === 'installBuiltinFeature' && request.args?.[0] === 'acpAgents') {
          acpState = {
            enabled: true,
            agents: [
              {
                id: 'antigravity',
                label: 'Antigravity ACP',
                provider: 'acp-antigravity',
                state: 'signedOut',
                canInstall: true,
                canSignIn: true,
                command: 'agy',
              },
            ],
          };
        }
        return { value: {} };
      },
    };
    dom.window.easyhubDesktop = api;

    let doneCount = 0;
    let tourStarted = 0;
    dom.window.addEventListener(START_INTERACTIVE_TOUR_EVENT, () => {
      tourStarted += 1;
    });

    await act(async () => {
      root.render(
        React.createElement(OnboardingWizard, {
          api,
          onDone: () => {
            doneCount += 1;
          },
        })
      );
    });

    const acpRow = dom.window.document.querySelector('[data-provider-slot="antigravity-acp"]');
    assert.ok(acpRow, 'Antigravity ACP row renders');
    assert.equal(acpRow.getAttribute('data-slot-index'), '2', '3rd slot (0-indexed 2)');
    assert.equal(acpRow.getAttribute('data-acp-command'), ANTIGRAVITY_ACP_COMMAND);
    assert.doesNotMatch(dom.window.document.body.textContent, /Bad Antigravity OAuth/);

    // 1-click Enable -> Install -> Sign in (never antigravity-oauth!)
    await act(async () => {
      acpRow.querySelector('button').click();
    });
    assert.deepEqual(calls.at(-1), { capability: 'setBuiltinToolEnabled', args: ['acpAgents', true] });

    const installBtn = dom.window.document.querySelector('[data-provider-slot="antigravity-acp"] button');
    assert.equal(installBtn.textContent.trim(), 'Install');
    await act(async () => {
      installBtn.click();
    });
    assert.deepEqual(calls.at(-1), { capability: 'installBuiltinFeature', args: ['acpAgents'] });

    const signInBtn = dom.window.document.querySelector('[data-provider-slot="antigravity-acp"] button');
    assert.equal(signInBtn.textContent.trim(), 'Sign in');
    await act(async () => {
      signInBtn.click();
    });
    assert.deepEqual(calls.at(-1), { capability: 'beginOAuthProviderLogin', args: ['acp-antigravity'] });

    // Jump to step 5 and trigger Finish & start tour.
    const progressBars = dom.window.document.querySelectorAll('.onboarding-progress-bar');
    assert.equal(progressBars.length, 5);
    await act(async () => {
      progressBars[4].click();
    });
    const tourBtn = dom.window.document.querySelector('.onboarding-start-tour');
    assert.ok(tourBtn, 'Step 5 offers Finish & start tour');
    await act(async () => {
      tourBtn.click();
    });
    assert.equal(doneCount, 1);
    assert.equal(tourStarted, 1);

    // StarterTour renders step progress dots for multi-stop tours.
    await act(async () => {
      root.render(
        React.createElement(StarterTour, {
          stops: [
            { target: 'body', title: 'Step 1', body: 'Body 1' },
            { target: 'body', title: 'Step 2', body: 'Body 2' },
          ],
          onClose: () => {},
        })
      );
    });
    assert.equal(dom.window.document.querySelectorAll('.starter-tour-dot').length, 2);
  } finally {
    await act(async () => root.unmount());
    restore();
  }
});

test('Model picker opens in 1 click when model is empty and shows Connect a provider when no provider is configured', async () => {
  const { dom, restore } = installTestDom(null, {
    jsdom: { url: 'https://easyhub.test/', pretendToBeVisual: true },
    expose: DOM_EXPOSE,
  });
  const container = dom.window.document.getElementById('root');
  const root = createRoot(container);
  try {
    resetSidebarReferenceCache();
    assert.equal(isModelSelectionEmpty('', ''), true);
    assert.equal(isModelSelectionEmpty('openai', ''), true);
    assert.equal(isModelSelectionEmpty('openai', 'gpt-5'), false);

    let pickerOpens = 0;
    const onOpen = (event) => {
      pickerOpens += 1;
      event.preventDefault();
    };
    dom.window.addEventListener(OPEN_MODEL_PICKER_EVENT, onOpen);
    assert.equal(requestOpenModelPickerOnEmpty('', ''), true);
    assert.equal(pickerOpens, 1);
    assert.equal(requestOpenModelPickerOnEmpty('openai', 'gpt-5'), false);
    assert.equal(pickerOpens, 1);

    // When no provider is configured yet, ComposerModelControls shows "Connect a provider" empty state.
    updateSidebarReference('providerSetup', { api: [], oauth: [] });
    const openedSettings = [];
    await act(async () => {
      root.render(
        React.createElement(ComposerModelControls, {
          provider: '',
          model: '',
          effort: '',
          fast: false,
          fastCapable: false,
          modelAside: null,
          transitioning: false,
          commandBusy: false,
          paneActive: true,
          invokeResult: async () => undefined,
          applySnapshot: () => {},
          onOpenSettings: (section) => openedSettings.push(section),
        })
      );
    });

    const connectBtn = container.querySelector('[data-empty-state="connect-provider"]');
    assert.ok(connectBtn, 'Connect a provider empty state renders when no provider is configured');
    assert.equal(connectBtn.textContent.trim(), 'Connect a provider');
    await act(async () => {
      connectBtn.click();
    });
    assert.deepEqual(openedSettings, ['providers']);
    assert.equal(pickerOpens, 1, 'Connect a provider click must open Providers settings, not model picker');
  } finally {
    await act(async () => root.unmount());
    resetSidebarReferenceCache();
    restore();
  }
});
