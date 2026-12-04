#!/usr/bin/env node
// That a easyhub and the easyhubd beside it are one release's pair, told by easyhub itself. easyhub hands a line that names a helper
// subcommand to the easyhubd beside it only when that one's `--version` is easyhub's own (easyhub-entry main.rs and handoff.rs
// `daemon_beside`); the run is then easyhubd's, with easyhub's streams and exit status, and anything else is easyhub's refusal: exit 1,
// a line on stderr, nothing on stdout. `search-worker --help` is answered by easyhubd's argument parser, which prints the
// subcommand's help on stdout and exits 0 before anything starts.
//
// The signal is easyhub's answer equal to the answer of the easyhubd beside it to the same line, run directly: exit 0 both, the same
// stdout, not empty. It holds whatever either program's words are, and stderr is not read (a container under emulation adds its
// own lines there); a easyhubd of another version, or none, leaves easyhub's refusal, which has neither the status nor the stdout.
//
// Usage: node scripts/ci/check-program-pair.mjs -- <easyhub> | <wrapper...> <easyhub>   (the wrapper: a container that runs both)
import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

/** The line run on both programs: a helper subcommand's help. */
export const PAIR_CHECK_ARGS = ['search-worker', '--help'];

/** The easyhubd beside the easyhub at `path`, in the form the path is given (a container's path stays one). */
export function daemonBeside(path) {
  if (!/(?:^|[\\/])easyhub(?:\.exe)?$/.test(path)) throw new Error(`${path} is not a easyhub program`);
  return path.replace(/easyhub(\.exe)?$/, 'easyhubd$1');
}

/**
 * The problem with the pair, from what `easyhub` and `easyhubd` (spawnSync results of PAIR_CHECK_ARGS) ended with, or null when
 * easyhub's answer is the easyhubd's.
 */
export function pairProblem({ easyhub, easyhubd }) {
  if (easyhubd.error) return `the easyhubd beside easyhub did not end: ${easyhubd.error.code ?? easyhubd.error.message}`;
  if (easyhubd.status !== 0 || !String(easyhubd.stdout ?? '').trim())
    return `the easyhubd beside easyhub answers ${PAIR_CHECK_ARGS.join(' ')} with exit ${easyhubd.status} and no help, so easyhub's hand-off cannot be told: ${String(easyhubd.stderr ?? '').trim() || 'nothing on stderr'}`;
  if (easyhub.error) return `easyhub did not end: ${easyhub.error.code ?? easyhub.error.message}`;
  if (easyhub.status === 0 && easyhub.stdout === easyhubd.stdout) return null;
  return `easyhub did not hand ${PAIR_CHECK_ARGS.join(' ')} to the easyhubd beside it (exit ${easyhub.status}): ${String(easyhub.stderr ?? '').trim() || 'nothing on stderr'}`;
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const command = process.argv.slice(process.argv.indexOf('--') + 1);
  if (!process.argv.includes('--') || !command.length) throw new Error('usage: check-program-pair.mjs -- [<wrapper...>] <easyhub>');
  const wrapper = command.slice(0, -1);
  const ran = (program) =>
    spawnSync(wrapper[0] ?? program, [...wrapper.slice(1), ...(wrapper.length ? [program] : []), ...PAIR_CHECK_ARGS], {
      encoding: 'utf8',
      timeout: 120_000,
      windowsHide: true,
    });
  const problem = pairProblem({ easyhubd: ran(daemonBeside(command.at(-1))), easyhub: ran(command.at(-1)) });
  if (problem) {
    console.error(problem);
    process.exit(1);
  }
  console.log(`${command.at(-1)} handed ${PAIR_CHECK_ARGS.join(' ')} to the easyhubd of its own version`);
}
