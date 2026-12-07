import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { INJECTED_DISPLAY_BLOCK_TAGS } from '../../../apps/desktop/src/shared/desktop-runtime/runtime/shared/injected-display-text.mjs';
import { isInternalTranscriptDisplayText } from './tool-execution-contract.mjs';

test('injected authority tags stay pinned across JS transcript rules and Rust harness escaping', () => {
  for (const tag of INJECTED_DISPLAY_BLOCK_TAGS) {
    assert.equal(isInternalTranscriptDisplayText(`<${tag}>payload</${tag}>`), true, `JS transcript rule must recognize <${tag}>`);
  }

  const protocolSource = readFileSync(
    new URL('../../../native/core/crates/easyhub-protocol/src/text_class.rs', import.meta.url),
    'utf8'
  );
  const protocolMatch = /pub const INJECTED_AUTHORITY_TAGS:\s*\[&str;\s*\d+\]\s*=\s*\[([^\]]+)\]/s.exec(protocolSource);
  assert.ok(protocolMatch, 'INJECTED_AUTHORITY_TAGS constant must exist in easyhub-protocol');
  const rustTags = [...protocolMatch[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  assert.deepEqual([...rustTags].sort(), [...INJECTED_DISPLAY_BLOCK_TAGS].sort());

  const harnessSource = readFileSync(
    new URL('../../../native/core/crates/easyhub-tools/src/exec/text.rs', import.meta.url),
    'utf8'
  );
  const wordsMatch = /const HARNESS_WORDS:\s*\[&str;\s*\d+\]\s*=\s*\[([^\]]+)\]/s.exec(harnessSource);
  assert.ok(wordsMatch, 'HARNESS_WORDS constant must exist in easyhub-tools');
  const harnessWords = new Set([...wordsMatch[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]));
  for (const tag of INJECTED_DISPLAY_BLOCK_TAGS) {
    // Hyphenated/underscored/namespaced tags are escaped by punctuation rules; bare words must be in HARNESS_WORDS.
    if (!/[-_:]/.test(tag)) {
      assert.ok(harnessWords.has(tag), `bare authoritative tag <${tag}> must be listed in HARNESS_WORDS`);
    }
  }
});
