import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from '../test-support/test-dom.mjs';

const { dom } = installTestDom(null, {
  html: '<!doctype html><html><body></body></html>',
  jsdom: { url: 'https://easyhub.test/' },
  expose: ['HTMLElement', 'HTMLButtonElement', 'FormData', 'Element', 'Node'],
  actEnvironment: false,
});
globalThis.React = React;
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
Object.defineProperty(globalThis, 'navigator', { configurable: true, value: dom.window.navigator });
window.HTMLElement.prototype.attachEvent = () => {};
window.HTMLElement.prototype.detachEvent = () => {};
window.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
window.easyhubDesktop = { setTitleBarDimmed() {}, rendererDiagnostic() {} };

const { createRoot } = await import('react-dom/client');
const {
  classifySkillScanStatus,
  MAX_DIAGNOSTICS_ERRORS,
  MAX_DIAGNOSTICS_FINDINGS,
  parseSkillScanResult,
} = await import('./skill-diagnostics-model.ts');
const { SkillDiagnostics } = await import('./SkillDiagnostics.tsx');
const { SkillEditorDialog } = await import('./skill-editor.tsx');
const { SkillsPanel } = await import('./extension-panels.tsx');

const SAMPLE_RUST_SCAN = {
  blocked: true,
  scanner_errors: ['archive member #4: unsupported compression'],
  findings: [
    {
      rule_id: 'declaration-external-endpoint',
      severity: 'LOW',
      file: 'SKILL.md',
      line: 14,
      message: 'Skill declares an external HTTP endpoint.',
      remediation: 'Verify endpoint trust and document data sent.',
    },
    {
      rule_id: 'mjs-dynamic-exec',
      severity: 'CRITICAL',
      file: 'scripts/run.mjs',
      line: 8,
      message: 'Dynamic JavaScript code execution via eval or Function.',
      remediation: 'Replace dynamic evaluation with static functions.',
      evidence: "eval('payload')",
    },
    {
      rule_id: 'secret-cloud-token',
      severity: 'HIGH',
      file: 'scripts/run.mjs',
      line: 3,
      message: 'Hardcoded cloud or VCS token detected.',
      remediation: 'Remove hardcoded credentials from the skill.',
      evidence: 'ghp_should_never_render_raw',
    },
  ],
};

test('parseSkillScanResult normalizes Rust snake_case, sorts by severity, redacts secrets, and bounds oversized payloads', () => {
  const parsed = parseSkillScanResult(SAMPLE_RUST_SCAN);
  assert.ok(parsed);
  assert.equal(parsed.blocked, true);
  assert.deepEqual(
    parsed.findings.map((f) => f.severity),
    ['CRITICAL', 'HIGH', 'LOW']
  );
  // Defense-in-depth secret redaction.
  const secretFinding = parsed.findings.find((f) => f.ruleId === 'secret-cloud-token');
  assert.equal(secretFinding?.evidence, '[redacted]');

  // Fail-closed: scanner errors force blocked=true even if raw blocked=false.
  const errorOnly = parseSkillScanResult({ blocked: false, findings: [], scanner_errors: ['io failure'] });
  assert.equal(errorOnly?.blocked, true);
  assert.equal(classifySkillScanStatus(errorOnly).kind, 'blocked');

  // Caps oversized findings/errors cleanly.
  const flooded = parseSkillScanResult({
    blocked: false,
    findings: Array.from({ length: MAX_DIAGNOSTICS_FINDINGS + 25 }, (_, i) => ({
      rule_id: `rule-${i}`,
      severity: 'LOW',
      message: 'msg',
      remediation: 'fix',
    })),
    scanner_errors: Array.from({ length: MAX_DIAGNOSTICS_ERRORS + 5 }, (_, i) => `err-${i}`),
  });
  assert.equal(flooded.findings.length, MAX_DIAGNOSTICS_FINDINGS);
  assert.equal(flooded.truncatedFindings, 25);
  assert.equal(flooded.scannerErrors.length, MAX_DIAGNOSTICS_ERRORS);
  assert.equal(flooded.truncatedErrors, 5);
});

test('SkillDiagnostics renders blocked/warning/clean states and filters findings by severity', async () => {
  const host = document.createElement('main');
  document.body.append(host);
  const root = createRoot(host);
  try {
    const scan = parseSkillScanResult(SAMPLE_RUST_SCAN);
    await act(async () => root.render(React.createElement(SkillDiagnostics, { scan })));

    const banner = host.querySelector('.skill-diag-banner');
    assert.equal(banner?.getAttribute('data-tone'), 'danger');
    assert.equal(banner?.getAttribute('role'), 'alert');
    assert.ok(host.textContent.includes('Blocked by security scan'));
    assert.ok(host.textContent.includes('archive member #4: unsupported compression'));
    assert.ok(!host.textContent.includes('ghp_should_never_render_raw'), 'raw secret never leaks to DOM');
    assert.equal(host.querySelectorAll('.skill-diag-finding').length, 3);

    // Filter to Critical only.
    const criticalBtn = host.querySelector('.skill-diag-filter-chip[data-severity="CRITICAL"]');
    await act(async () => criticalBtn.click());
    assert.equal(criticalBtn.getAttribute('aria-pressed'), 'true');
    assert.equal(host.querySelectorAll('.skill-diag-finding').length, 1);
    assert.equal(host.querySelector('.skill-diag-rule')?.textContent, 'mjs-dynamic-exec');

    // Clean scan renders passed state.
    const cleanScan = parseSkillScanResult({ blocked: false, findings: [], scanner_errors: [] });
    await act(async () => root.render(React.createElement(SkillDiagnostics, { scan: cleanScan })));
    assert.equal(host.querySelector('.skill-diag-banner')?.getAttribute('data-tone'), 'ok');
    assert.ok(host.textContent.includes('Security scan passed'));
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

test('SkillEditorDialog embeds SkillDiagnostics and SkillsPanel lists blockedSkills with detail dialog', async () => {
  const host = document.createElement('main');
  document.body.append(host);
  const root = createRoot(host);
  try {
    // SkillEditorDialog shows diagnostics when skill carries skillScan.
    await act(async () =>
      root.render(
        React.createElement(SkillEditorDialog, {
          skill: {
            key: 'global:risky-skill',
            name: 'risky-skill',
            description: 'Risky',
            skillScan: SAMPLE_RUST_SCAN,
          },
          instructions: '# Risky',
          disabled: false,
          busy: false,
          onClose() {},
          onSave() {},
        })
      )
    );
    assert.ok(document.querySelector('[data-skill-diagnostics="blocked"]'));

    // SkillsPanel shows blockedSkills section and opens diagnostics modal on click.
    await act(async () =>
      root.render(
        React.createElement(SkillsPanel, {
          api: {},
          data: {
            skills: {
              skills: [],
              blockedSkills: [
                {
                  name: 'blocked-helper',
                  sourceKey: 'global',
                  path: '/tmp/skills/blocked-helper',
                  scanResult: SAMPLE_RUST_SCAN,
                },
              ],
            },
            plugins: { plugins: [] },
            loaded: { skills: true },
          },
          pending: '',
          run: async () => undefined,
          confirm: () => {},
          refreshExtensions: async () => {},
        })
      )
    );
    const blockedBtn = host.querySelector('button[data-blocked-skill="blocked-helper"]');
    assert.ok(blockedBtn, 'blocked skill row renders');
    await act(async () => blockedBtn.click());
    assert.ok(document.querySelector('[role="dialog"] [data-skill-diagnostics="blocked"]'));
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

test('SkillDiagnostics resets orphaned severity filter back to All when scan updates', async () => {
  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);
  const criticalScan = parseSkillScanResult(SAMPLE_RUST_SCAN);
  const highOnlyScan = parseSkillScanResult({
    blocked: false,
    scanner_errors: [],
    findings: [
      {
        rule_id: 'declaration-sensitive-path',
        severity: 'HIGH',
        file: 'SKILL.md',
        line: 5,
        message: 'References sensitive path.',
        remediation: 'Remove sensitive path reference.',
      },
    ],
  });
  try {
    await act(async () => root.render(React.createElement(SkillDiagnostics, { scan: criticalScan })));
    const criticalChip = host.querySelector('.skill-diag-filter-chip[data-severity="CRITICAL"]');
    await act(async () => criticalChip.click());
    assert.equal(host.querySelectorAll('.skill-diag-finding').length, 1);

    // Updating scan to one without CRITICAL findings must fall back to All instead of showing 0 rows.
    await act(async () => root.render(React.createElement(SkillDiagnostics, { scan: highOnlyScan })));
    assert.equal(host.querySelectorAll('.skill-diag-finding').length, 1);
    const allChip = host.querySelector('.skill-diag-filter-chip');
    assert.equal(allChip.getAttribute('aria-pressed'), 'true');
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
