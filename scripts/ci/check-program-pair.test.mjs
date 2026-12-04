import assert from 'node:assert/strict';
import test from 'node:test';

import { daemonBeside, pairProblem } from './check-program-pair.mjs';

const HELP = 'The search helper ...\n\nUsage: easyhubd search-worker\n\nOptions:\n  -h, --help  Print help\n';
const answered = { status: 0, stdout: HELP, stderr: '' };
const refused = (line) => ({ status: 1, stdout: '', stderr: `easyhub: ${line}\n` });

// What easyhub answers beside the easyhubd of its version, beside another version's (run 46204864593) or none, as easyhubd answers
// the same line itself.
test("the pair passes only when easyhub's answer is the easyhubd's, whatever either says on stderr", () => {
  assert.equal(pairProblem({ easyhub: answered, easyhubd: answered }), null);
  // a container under emulation: the lines it adds are not the signal
  const warned = { ...answered, stderr: 'WARNING: The requested image\'s platform (linux/arm64) does not match the detected host platform\n' };
  assert.equal(pairProblem({ easyhub: warned, easyhubd: { ...answered, stderr: '[easyhub-spawn] the warden ended before its owner\n' } }), null);
  assert.match(
    pairProblem({ easyhub: refused('D:\\npm\\easyhubd.exe reports "easyhubd 1.5.0", not easyhubd 1.5.1: it is not the easyhubd of this program\'s version'), easyhubd: answered }),
    /did not hand search-worker --help .*\(exit 1\): easyhub: .*reports "easyhubd 1\.5\.0", not easyhubd 1\.5\.1/
  );
  // reworded, easyhub's refusal is still not the easyhubd's answer
  assert.match(pairProblem({ easyhub: refused('the core beside this program is of another release'), easyhubd: answered }), /did not hand/);
  assert.match(pairProblem({ easyhub: { ...answered, stdout: `${HELP}more` }, easyhubd: answered }), /did not hand/);
  assert.match(pairProblem({ easyhub: refused('x'), easyhubd: { status: null, error: Object.assign(new Error('spawnSync ENOENT'), { code: 'ENOENT' }) } }), /easyhubd beside easyhub did not end: ENOENT/);
  assert.match(pairProblem({ easyhub: answered, easyhubd: { status: 2, stdout: '', stderr: "error: unrecognized subcommand 'search-worker'\n" } }), /cannot be told/);
  assert.match(pairProblem({ easyhub: { status: null, error: Object.assign(new Error('spawnSync ETIMEDOUT'), { code: 'ETIMEDOUT' }) }, easyhubd: answered }), /easyhub did not end: ETIMEDOUT/);
});

test('the easyhubd checked is the one beside the easyhub given, in the form its path is given', () => {
  assert.equal(daemonBeside('out/easyhub'), 'out/easyhubd');
  assert.equal(daemonBeside('out/easyhub.exe'), 'out/easyhubd.exe');
  assert.equal(daemonBeside('D:\\a\\out\\easyhub.exe'), 'D:\\a\\out\\easyhubd.exe');
  assert.throws(() => daemonBeside('out/easyhubd'), /not a easyhub program/);
});
