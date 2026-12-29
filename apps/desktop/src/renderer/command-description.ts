// Pure helpers translating common shell commands into concise plain-language
// descriptions and identifying destructive shell operations. Raw commands
// remain visible in approval cards.

const ENV_ASSIGNMENT = /^[A-Za-z_][A-Za-z0-9_]*=/;

function tokenizeSimple(input: string): string[] {
  const tokens: string[] = [];
  let current = '';
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < input.length; i += 1) {
    const ch = input[i];
    if (quote) {
      if (ch === quote) quote = null;
      else current += ch;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (/\s/.test(ch)) {
      if (current) {
        tokens.push(current);
        current = '';
      }
      continue;
    }
    current += ch;
  }
  if (current) tokens.push(current);
  return tokens;
}

/** Picks the primary executable command segment (skipping leading `cd ... &&` and env vars). */
function extractPrimarySegment(raw: string): string[] {
  const segments = raw
    .split(/\s*(?:&&|;)\s*/)
    .map((part) => part.trim())
    .filter(Boolean);
  for (const segment of segments) {
    const pipeHead = segment.split(/\s*\|\s*/)[0]?.trim() ?? '';
    const tokens = tokenizeSimple(pipeHead);
    let idx = 0;
    while (idx < tokens.length && ENV_ASSIGNMENT.test(tokens[idx])) idx += 1;
    if (tokens[idx] === 'sudo' || tokens[idx] === 'env') idx += 1;
    while (idx < tokens.length && ENV_ASSIGNMENT.test(tokens[idx])) idx += 1;
    const head = tokens[idx];
    if (!head) continue;
    if ((head === 'cd' || head === 'export' || head === 'set') && segments.length > 1) continue;
    return tokens.slice(idx);
  }
  return tokenizeSimple(raw);
}

function firstPositional(args: string[]): string {
  return args.find((arg) => arg && !arg.startsWith('-')) ?? '';
}

function hasAnyFlag(args: string[], flags: readonly string[]): boolean {
  return args.some((arg) => {
    if (flags.includes(arg)) return true;
    if (arg.startsWith('-') && !arg.startsWith('--') && arg.length > 2) {
      return flags.some((flag) => flag.length === 2 && flag.startsWith('-') && arg.includes(flag[1]));
    }
    return false;
  });
}

function describeGit(args: string[]): string {
  const sub = args[0] ?? '';
  const rest = args.slice(1);
  switch (sub) {
    case 'status':
      return 'Check Git repository status';
    case 'diff':
      return 'Inspect Git changes';
    case 'log':
      return 'View Git commit history';
    case 'add':
      return 'Stage files for Git commit';
    case 'commit':
      return 'Create a Git commit';
    case 'push':
      return hasAnyFlag(rest, ['-f', '--force', '--force-with-lease'])
        ? 'Force-push Git commits to remote'
        : 'Push Git commits to remote';
    case 'pull':
      return 'Pull latest Git changes';
    case 'fetch':
      return 'Fetch updates from Git remote';
    case 'checkout':
    case 'switch':
      return rest.includes('--') ? 'Restore files from Git' : 'Switch Git branch';
    case 'branch':
      return hasAnyFlag(rest, ['-D', '-d', '--delete']) ? 'Delete a Git branch' : 'List or manage Git branches';
    case 'merge':
      return 'Merge a Git branch';
    case 'rebase':
      return 'Rebase Git commits';
    case 'reset':
      return rest.includes('--hard') ? 'Hard-reset Git working tree' : 'Reset Git index or commits';
    case 'clean':
      return 'Remove untracked Git files';
    case 'stash':
      return 'Stash Git working changes';
    case 'clone':
      return 'Clone a Git repository';
    case 'worktree':
      return 'Manage Git worktrees';
    default:
      return sub ? `Run git ${sub}` : 'Run Git command';
  }
}

function describePackageManager(bin: string, args: string[]): string {
  const sub = args[0] ?? '';
  const target = args[1] ?? '';
  if (sub === 'install' || sub === 'i' || sub === 'ci' || sub === 'add') {
    return `Install dependencies with ${bin}`;
  }
  if (sub === 'remove' || sub === 'uninstall' || sub === 'rm') {
    return `Remove packages with ${bin}`;
  }
  if (sub === 'test' || sub === 't') return `Run tests with ${bin}`;
  if (sub === 'build') return `Build project with ${bin}`;
  if (sub === 'lint') return `Lint project with ${bin}`;
  if (sub === 'run' && target) {
    if (target.includes('test')) return `Run "${target}" tests with ${bin}`;
    if (target.includes('build')) return `Run "${target}" build with ${bin}`;
    if (target.includes('lint') || target.includes('typecheck') || target.includes('check')) {
      return `Run "${target}" check with ${bin}`;
    }
    return `Run script "${target}" with ${bin}`;
  }
  return sub ? `Run ${bin} ${sub}` : `Run ${bin}`;
}

function describeDocker(args: string[]): string {
  const sub = args[0] ?? '';
  const next = args[1] ?? '';
  if (sub === 'compose') {
    if (next === 'up') return 'Start Docker Compose services';
    if (next === 'down') return 'Stop Docker Compose services';
    if (next === 'build') return 'Build Docker Compose images';
    if (next === 'logs') return 'Read Docker Compose logs';
    return next ? `Run docker compose ${next}` : 'Manage Docker Compose services';
  }
  switch (sub) {
    case 'build':
      return 'Build a Docker image';
    case 'run':
      return 'Run a Docker container';
    case 'exec':
      return 'Run a command inside a Docker container';
    case 'ps':
      return 'List Docker containers';
    case 'logs':
      return 'View Docker container logs';
    case 'rm':
    case 'rmi':
      return 'Remove Docker containers or images';
    case 'system':
      return next === 'prune' ? 'Prune unused Docker data' : 'Manage Docker system';
    default:
      return sub ? `Run docker ${sub}` : 'Run Docker command';
  }
}

function describeCargo(args: string[]): string {
  const sub = args[0] ?? '';
  switch (sub) {
    case 'test':
      return 'Run Rust tests with cargo';
    case 'build':
      return 'Build Rust crate with cargo';
    case 'check':
      return 'Type-check Rust crate with cargo';
    case 'clippy':
      return 'Run Clippy lints with cargo';
    case 'fmt':
      return 'Format Rust code with cargo';
    case 'run':
      return 'Run Rust binary with cargo';
    default:
      return sub ? `Run cargo ${sub}` : 'Run cargo';
  }
}

function describeFileOp(bin: string, args: string[]): string {
  const target = firstPositional(args);
  switch (bin) {
    case 'rm': {
      const recursive = hasAnyFlag(args, ['-r', '-R', '--recursive']);
      if (recursive) return target ? `Delete "${target}" recursively` : 'Delete files recursively';
      return target ? `Delete "${target}"` : 'Delete files';
    }
    case 'rmdir':
      return target ? `Remove directory "${target}"` : 'Remove directory';
    case 'mv':
      return 'Move or rename files';
    case 'cp':
      return hasAnyFlag(args, ['-r', '-R', '--recursive']) ? 'Copy directories and files' : 'Copy files';
    case 'mkdir':
      return target ? `Create directory "${target}"` : 'Create directory';
    case 'chmod':
      return 'Change file permissions';
    case 'chown':
      return 'Change file ownership';
    default:
      return `Run ${bin}`;
  }
}

function describeNetworkOp(bin: string, args: string[]): string {
  const url = args.find((arg) => /^https?:\/\//i.test(arg));
  const methodIndex = args.findIndex((arg) => arg === '-X' || arg === '--request');
  const method = methodIndex >= 0 ? (args[methodIndex + 1] ?? '').toUpperCase() : '';
  let host = '';
  if (url) {
    try {
      host = new URL(url).host;
    } catch {
      host = '';
    }
  }
  if (bin === 'wget') return host ? `Download from ${host}` : 'Download file over HTTP';
  if (method && method !== 'GET') return host ? `Send ${method} request to ${host}` : `Send ${method} HTTP request`;
  return host ? `Fetch data from ${host}` : 'Send HTTP request with curl';
}

/** Translates common shell commands into concise plain-language descriptions. */
export function describeShellCommand(command: string): string {
  const trimmed = String(command || '').trim();
  if (!trimmed) return 'Run shell command';
  const tokens = extractPrimarySegment(trimmed);
  if (tokens.length === 0) return 'Run shell command';
  const rawBin = tokens[0];
  const bin = rawBin.replace(/^.*[\\/]/, '').toLowerCase();
  const args = tokens.slice(1);

  if (bin === 'git') return describeGit(args);
  if (bin === 'npm' || bin === 'pnpm' || bin === 'yarn' || bin === 'bun') return describePackageManager(bin, args);
  if (bin === 'pytest' || bin === 'py.test') return 'Run Python tests with pytest';
  if (bin === 'python' || bin === 'python3') {
    if (args[0] === '-m' && args[1] === 'pytest') return 'Run Python tests with pytest';
    if (args[0] === '-m' && args[1]) return `Run Python module ${args[1]}`;
    const script = firstPositional(args);
    return script ? `Run Python script ${script}` : 'Run Python';
  }
  if (bin === 'pip' || bin === 'pip3' || bin === 'uv') {
    if (args.includes('install') || args[0] === 'sync') return `Install Python packages with ${bin}`;
    return `Run ${bin}`;
  }
  if (bin === 'cargo') return describeCargo(args);
  if (bin === 'docker' || bin === 'podman') return describeDocker(args);
  if (
    bin === 'rm' ||
    bin === 'rmdir' ||
    bin === 'mv' ||
    bin === 'cp' ||
    bin === 'mkdir' ||
    bin === 'chmod' ||
    bin === 'chown'
  ) {
    return describeFileOp(bin, args);
  }
  if (bin === 'curl' || bin === 'wget') return describeNetworkOp(bin, args);
  if (bin === 'ls' || bin === 'dir') return 'List directory contents';
  if (bin === 'find' || bin === 'fd') return 'Find files';
  if (bin === 'rg' || bin === 'grep' || bin === 'ag') return 'Search text in files';
  if (bin === 'cat' || bin === 'head' || bin === 'tail') return 'Read file contents';
  if (bin === 'node' || bin === 'tsx' || bin === 'npx') {
    const target = firstPositional(args);
    return target ? `Run ${target} with ${bin}` : `Run ${bin}`;
  }
  if (bin === 'go') {
    if (args[0] === 'test') return 'Run Go tests';
    if (args[0] === 'build') return 'Build Go package';
    return args[0] ? `Run go ${args[0]}` : 'Run Go command';
  }
  if (bin === 'make') return args[0] ? `Run make ${args[0]}` : 'Build with make';
  if (bin === 'kubectl') return args[0] ? `Run kubectl ${args[0]}` : 'Run kubectl';
  return `Run ${bin}`;
}

const DESTRUCTIVE_PATTERNS: readonly RegExp[] = [
  /(?:^|[\s;&|])rm\s+(?:[^;&|\n]*\s)?-(?:[a-zA-Z]*[rf][a-zA-Z]*\b|--recursive\b|--force\b)/i,
  /(?:^|[\s;&|])(?:rmdir|shred|srm|wipefs)\b/i,
  /(?:^|[\s;&|])(?:del|erase)\s+[^;&|\n]*\/[sqf]/i,
  /remove-item\b[^;&|\n]*-(?:recurse|force)\b/i,
  /\bgit\s+push\b[^;&|\n]*(?:--force(?:-with-lease)?\b|\s-f\b)/i,
  /\bgit\s+reset\s+--hard\b/i,
  /\bgit\s+clean\b[^;&|\n]*-[a-zA-Z]*f/i,
  /\bgit\s+checkout\s+--\s+\./i,
  /\bgit\s+branch\s+-D\b/,
  /\b(?:drop\s+(?:table|database|schema|index)|truncate\s+table)\b/i,
  /\bdelete\s+from\b/i,
  /(?:^|[\s;&|])(?:dd\s+if=|mkfs(?:\.[a-z0-9]+)?\b|fdisk\b|diskutil\s+erase)/i,
  /(?:^|[\s;&|])chmod\s+-R\s+777\b/i,
  /(?:^|[\s;&|])(?:kill\s+-9\b|killall\b|pkill\b|shutdown\b|reboot\b)/i,
  /\bdocker\s+(?:system|volume|image|container)\s+prune\b/i,
  /\bdocker\s+(?:rm|rmi|volume\s+rm)\b[^;&|\n]*(?:-f\b|--force\b)/i,
  /\bkubectl\s+delete\b/i,
];

/** Returns true when a shell command performs a destructive or irreversible action. */
export function isDestructiveCommand(command: string): boolean {
  const text = String(command || '').trim();
  if (!text) return false;
  return DESTRUCTIVE_PATTERNS.some((pattern) => pattern.test(text));
}
