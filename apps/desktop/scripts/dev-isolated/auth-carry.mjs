import { randomBytes } from 'node:crypto';
import { existsSync } from 'node:fs';
import { copyFile, lstat, mkdir, readdir, readFile, realpath, rename, rm, writeFile } from 'node:fs/promises';
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { persistentDevProfileDir } from '../dev-profile.mjs';
import { expiryFromAccessToken, normalizeExpiresAtMs } from '../oauth-token-expiry.mjs';
import {
  DEFAULT_TTL_MS,
  instancesDir,
  isPidAlive,
  isPlainObject,
  leasePath,
  NAME,
  readJson,
  sleep,
} from './constants.mjs';

const POOL_FILE = 'provider-accounts.json';
const CONFIG_FILE = 'easyhub-config.json';
/** Developer-only providers and their `agent.developer` option: hidden while it is off (ai_account/oauth_status.rs
 *  `oauth_available`). */
const DEVELOPER_OPTION = {
  'cursor-oauth': 'cursorOAuth',
  'devin-oauth': 'devinOAuth',
  'mimo-oauth': 'mimoOAuth',
};
const CREDENTIAL_FILE = /^(provider-accounts\.json|[a-z0-9-]+-oauth(-credentials)?\.json)$/;
const ACCOUNT_PROVIDER_DIR = /^[a-z0-9-]+$/;
/** The GPT subscription's credential, as named in the copied list. */
const GPT_CREDENTIAL = /^(openai-oauth\.json|provider-accounts\/openai-oauth\/[^/]+\.json)$/;
const REFRESH_TOKEN_KEYS = new Set(['refresh_token', 'refreshToken']);

/** The credential without any refresh token, however deeply nested. */
function withoutRefreshTokens(value) {
  if (Array.isArray(value)) return value.map(withoutRefreshTokens);
  if (!value || typeof value !== 'object') return value;
  return Object.fromEntries(
    Object.entries(value)
      .filter(([key]) => !REFRESH_TOKEN_KEYS.has(key))
      .map(([key, item]) => [key, withoutRefreshTokens(item)])
  );
}

/** A copy cannot refresh, so its GPT access token must outlive the lease. */
function assertAccessTokenOutlivesLease(credential, label, ttlMs) {
  const expiresAt =
    normalizeExpiresAtMs(credential?.expires_at ?? credential?.expiresAt) ||
    expiryFromAccessToken(credential?.access_token);
  const now = Date.now();
  if (expiresAt > now + ttlMs) return;
  const prefix = `--copy-auth: the kept dev profile's GPT sign-in (${label})`;
  const never =
    'A refresh token is never copied (refreshing it in an isolated instance would sign the kept profile out).';
  if (expiresAt <= now) {
    const problem = expiresAt ? 'is expired' : 'has no readable access-token expiry';
    throw new Error(
      `${prefix} ${problem}. ${never} Open the kept dev app once (npm run dev in apps/desktop) so it refreshes, then start again.`
    );
  }
  // The kept app refreshes only within minutes of expiry, so opening it now would not help.
  const minutes = Math.floor((expiresAt - now) / 60_000);
  throw new Error(
    `${prefix} is valid for only ${minutes} more minutes, less than this ${Math.round(ttlMs / 60_000)}-minute lease. ` +
      `${never} ${minutes >= 2 ? `Start with --ttl-minutes ${minutes - 1} or less, or try` : 'Try'} again once it is ` +
      'near expiry (the kept dev app refreshes it then).'
  );
}

/** Runs an fs lookup that names the dev-profile path in its failure; a missing path yields null when optional. */
async function readDevSource(lookup, path, { optional = false } = {}) {
  try {
    return await lookup(path);
  } catch (error) {
    if (optional && error.code === 'ENOENT') return null;
    throw new Error(`--copy-auth: cannot read the kept dev profile at ${path} (${error.code ?? error.message}).`, {
      cause: error,
    });
  }
}

/** The directory holding the kept-profile root (LOCALAPPDATA or the home directory) for a
 *  `<base>/easyhub-dev/<name>` profile. It is the user's own location, so it is where trust starts. */
export const devTrustedRoot = (devProfileDir) => resolve(devProfileDir, '..', '..');

const foldCase = (path) => (process.platform === 'win32' ? path.toLowerCase() : path);

/** A credential source is only ever a real directory or file below the trusted root: links
 *  and junctions could point anywhere, so they are refused. */
function assertNotLink(stat, path) {
  if (stat.isSymbolicLink()) throw new Error(`--copy-auth: refusing ${path}: it is a symlink or junction.`);
}

/** lstat of `path` after proving every component below the trusted root is a real entry: lstat rejects symlinks and
 *  junctions, and each realpath must equal its expected location. Null when optional and `path` is absent. */
async function lstatTrusted(trustedRoot, path, { optional = false } = {}) {
  const root = resolve(trustedRoot);
  const below = relative(root, resolve(path));
  if (!below || below === '..' || below.startsWith(`..${sep}`) || isAbsolute(below)) {
    throw new Error(`--copy-auth: refusing ${path}: it is outside the trusted dev tree ${root}.`);
  }
  let current = root;
  let expected = await readDevSource(realpath, root);
  let stat = null;
  for (const part of below.split(sep)) {
    current = join(current, part);
    expected = join(expected, part);
    stat = await readDevSource(lstat, current, { optional });
    if (!stat) return null;
    assertNotLink(stat, current);
    const actual = await readDevSource(realpath, current);
    if (foldCase(actual) !== foldCase(expected)) {
      throw new Error(`--copy-auth: refusing ${current}: it resolves to ${actual} through a symlink or junction.`);
    }
  }
  return stat;
}

async function readDevDir(path) {
  try {
    return await readdir(path);
  } catch (error) {
    throw new Error(`--copy-auth: cannot read ${path} (${error.code ?? error.message}).`, { cause: error });
  }
}

export async function assertDevFile(trustedRoot, path, { optional = false } = {}) {
  const stat = await lstatTrusted(trustedRoot, path, { optional });
  if (!stat) return;
  if (!stat.isFile()) throw new Error(`--copy-auth: ${path} is not a regular file.`);
}

/** Writes one sign-in without its refresh tokens: OAuth refresh tokens rotate, so a copy that
 *  refreshed would invalidate the kept profile's own. The parse error is not chained or quoted:
 *  it can echo file content. */
async function copyCredential(source, destination, label, ttlMs) {
  const text = await readDevSource((path) => readFile(path, 'utf8'), source);
  let credential;
  try {
    credential = JSON.parse(text);
  } catch {
    throw new Error(`--copy-auth: ${label} in the kept dev profile is not valid JSON.`);
  }
  if (GPT_CREDENTIAL.test(label)) assertAccessTokenOutlivesLease(credential, label, ttlMs);
  await writeFile(destination, JSON.stringify(withoutRefreshTokens(credential)), { mode: 0o600 });
}

/** Opt-in: copy provider sign-ins from the kept dev profile (never ~/.easyhub), without their
 *  refresh tokens, and refuse a GPT sign-in whose access token expires within `ttlMs`.
 *  Source is only read. A missing or unreadable profile, or any link from the trusted root down
 *  to a source, fails instead of copying nothing or copying from outside the kept dev tree. */
export async function copyDevAuth(
  dataDir,
  {
    devProfileDir = persistentDevProfileDir('default'),
    trustedRoot = devTrustedRoot(devProfileDir),
    ttlMs = DEFAULT_TTL_MS,
    skip = new Set(),
    required = true,
  } = {}
) {
  const source = join(devProfileDir, 'data');
  for (const dir of [devProfileDir, source]) {
    const stat = await lstatTrusted(trustedRoot, dir);
    if (!stat.isDirectory()) throw new Error(`--copy-auth: ${dir} is not a directory.`);
  }
  const copied = [];
  for (const entry of (await readDevDir(source)).filter((name) => CREDENTIAL_FILE.test(name) && !skip.has(name))) {
    await assertDevFile(trustedRoot, join(source, entry));
    if (entry === POOL_FILE) await copyFile(join(source, entry), join(dataDir, entry));
    else await copyCredential(join(source, entry), join(dataDir, entry), entry, ttlMs);
    copied.push(entry);
  }
  // Every account but a provider's default keeps its credential in
  // provider-accounts/<provider>/<id>.json; the pool file alone names accounts
  // whose sign-ins would then be missing.
  const accountsDir = join(source, 'provider-accounts');
  if (await lstatTrusted(trustedRoot, accountsDir, { optional: true })) {
    for (const provider of (await readDevDir(accountsDir)).filter((name) => ACCOUNT_PROVIDER_DIR.test(name))) {
      const providerDir = join(accountsDir, provider);
      const stat = await lstatTrusted(trustedRoot, providerDir);
      if (!stat.isDirectory()) continue;
      const accounts = (await readDevDir(providerDir)).filter((name) => name.endsWith('.json'));
      if (accounts.length) await mkdir(join(dataDir, 'provider-accounts', provider), { recursive: true });
      for (const entry of accounts) {
        const label = `provider-accounts/${provider}/${entry}`;
        if (skip.has(label)) continue;
        await assertDevFile(trustedRoot, join(providerDir, entry));
        const destination = join(dataDir, 'provider-accounts', provider, entry);
        await copyCredential(join(providerDir, entry), destination, label, ttlMs);
        copied.push(label);
      }
    }
  }
  const secretsDir = join(source, 'secrets');
  if (await lstatTrusted(trustedRoot, secretsDir, { optional: true })) {
    // A connector sign-in is a grant whose refresh token rotates: the instance signs in for itself.
    const secrets = (await readDevDir(secretsDir)).filter(
      (name) => name.endsWith('.dpapi') && !name.startsWith('mcp-oauth.')
    );
    if (secrets.length) await mkdir(join(dataDir, 'secrets'), { recursive: true });
    for (const entry of secrets) {
      await assertDevFile(trustedRoot, join(secretsDir, entry));
      await copyFile(join(secretsDir, entry), join(dataDir, 'secrets', entry));
      copied.push(`secrets/${entry}`);
    }
  }
  if (!copied.length && required) {
    throw new Error(`--copy-auth: the kept dev profile at ${devProfileDir} has no provider sign-ins to copy.`);
  }
  return copied;
}

// ── sign-ins kept between instances ─────────────────────────────────────────

const CARRY_DIR = 'dev-isolated-auth';
const HOLDER_FILE = 'holder.json';
const CARRY_ENTRY = /^[a-z0-9-]+\.json$/;
const ACCOUNT_FILE = /^provider-accounts\/([a-z0-9-]+)\/([a-z0-9-]+)\.json$/;
// native/core/crates/easyhub-ai/src/accounts/mod.rs MAX_ACCOUNTS: a longer list makes the core read the roster as damaged.
const MAX_ACCOUNTS = 20;

/** Where instances keep sign-ins: always the kept profile's own folder, which the kept dev app never reads. */
export const carryStoreDir = (devProfileDir) => join(devProfileDir, CARRY_DIR);

/** The provider an instance credential file belongs to, or null for anything else. */
function credentialProvider(rel) {
  if (CREDENTIAL_FILE.test(rel) && rel !== POOL_FILE) return rel.replace(/\.json$/, '').replace(/-credentials$/, '');
  return ACCOUNT_FILE.exec(rel)?.[1] ?? null;
}

/** The roster account id a credential file belongs to: `default` for the provider's own file. */
const accountIdOf = (rel) => ACCOUNT_FILE.exec(rel)?.[2] ?? 'default';

function hasRefreshToken(value) {
  if (Array.isArray(value)) return value.some(hasRefreshToken);
  if (!value || typeof value !== 'object') return false;
  return Object.entries(value).some(
    ([key, item]) => (REFRESH_TOKEN_KEYS.has(key) && typeof item === 'string' && item !== '') || hasRefreshToken(item)
  );
}

async function writePrivateJson(path, value) {
  const temporary = `${path}.${process.pid}.${randomBytes(4).toString('hex')}.tmp`;
  await writeFile(temporary, JSON.stringify(value), { mode: 0o600 });
  await rename(temporary, path);
}

/** Parsed JSON of a file already proven a regular file; a parse error names the file, never its content. */
async function readTrustedJson(path, label) {
  const text = await readDevSource((file) => readFile(file, 'utf8'), path);
  try {
    return JSON.parse(text);
  } catch {
    throw new Error(`${label} is not valid JSON.`);
  }
}

/** One isolated root, however a shell spelled it: Windows paths differ in case (`c:\` and `C:\`) and name one folder. */
const rootKey = (root) => (process.platform === 'win32' ? resolve(root).toLowerCase() : resolve(root));
const sameHolder = (a, b) =>
  isPlainObject(a) &&
  isPlainObject(b) &&
  typeof a.root === 'string' &&
  typeof b.root === 'string' &&
  rootKey(a.root) === rootKey(b.root) &&
  a.name === b.name &&
  a.startedAt === b.startedAt;

/** Serializes claims and write-backs between starters and stoppers of every isolated root. */
async function withCarryLock(store, run) {
  const lock = join(store, '.lock');
  for (let attempt = 0; ; attempt += 1) {
    try {
      await writeFile(lock, String(process.pid), { flag: 'wx' });
      break;
    } catch (error) {
      if (error.code !== 'EEXIST') throw error;
      const owner = Number(await readFile(lock, 'utf8').catch(() => ''));
      const age = await lstat(lock).then(
        (info) => Date.now() - info.mtimeMs,
        () => 0
      );
      if (owner ? !isPidAlive(owner) : age > 10_000) {
        await rm(lock, { force: true });
        continue;
      }
      if (attempt >= 300) throw new Error(`Kept sign-ins: ${lock} stays held by pid ${owner || 'unknown'}.`);
      await sleep(100);
    }
  }
  try {
    return await run();
  } finally {
    await rm(lock, { force: true });
  }
}

/** The holder record as written, or undefined when there is no record. */
async function readHolder(trustedRoot, store) {
  const path = join(store, HOLDER_FILE);
  if (!(await lstatTrusted(trustedRoot, path, { optional: true }))) return undefined;
  await assertDevFile(trustedRoot, path);
  return readTrustedJson(path, `Kept sign-ins: the holder record ${path}`);
}

/** Why the kept sign-ins are in use, or null when free. Free is only no record, or a record whose lease is gone or
 *  is another start's; a record or lease that cannot be read, or does not say what it must, holds them: stopInstance
 *  drops a lease only once its instance is gone. */
async function carryHeldBy(trustedRoot, store) {
  let holder;
  try {
    holder = await readHolder(trustedRoot, store);
  } catch (error) {
    return error.message;
  }
  if (holder === undefined) return null;
  if (!isPlainObject(holder) || typeof holder.root !== 'string' || !NAME.test(holder.name ?? '')) {
    return `${join(store, HOLDER_FILE)} names no instance`;
  }
  const stop = `stop it with npm run dev:isolated:stop -- --name ${holder.name}`;
  let lease;
  try {
    lease = JSON.parse(await readFile(leasePath(holder.root, holder.name), 'utf8'));
  } catch (error) {
    if (error.code === 'ENOENT') return null;
    return `the lease of isolated instance "${holder.name}" (${holder.root}) cannot be read; ${stop}`;
  }
  if (!isPlainObject(lease) || typeof lease.startedAt !== 'string') {
    return `the lease of isolated instance "${holder.name}" (${holder.root}) cannot be read; ${stop}`;
  }
  if (lease.startedAt !== holder.startedAt) return null;
  return `isolated instance "${holder.name}" (${holder.root}, started ${holder.startedAt}) holds them; ${stop}`;
}

/** The carry store, created below the kept profile when absent; only real directories below the trusted root. */
async function ensureCarryStore(trustedRoot, devProfileDir) {
  const store = carryStoreDir(devProfileDir);
  const stat = await lstatTrusted(trustedRoot, store, { optional: true });
  if (!stat) {
    await mkdir(store, { recursive: true });
    await lstatTrusted(trustedRoot, store);
  } else if (!stat.isDirectory()) throw new Error(`Kept sign-ins: ${store} is not a directory.`);
  return store;
}

/** The kept sign-ins, by provider. */
async function readCarriedEntries(trustedRoot, store) {
  const entries = new Map();
  for (const file of (await readDevDir(store)).filter((name) => CARRY_ENTRY.test(name) && name !== HOLDER_FILE)) {
    const path = join(store, file);
    await assertDevFile(trustedRoot, path);
    const entry = await readTrustedJson(path, `Kept sign-ins: ${path}`);
    if (!isPlainObject(entry?.files)) throw new Error(`Kept sign-ins: ${path} holds no sign-in.`);
    entries.set(file.slice(0, -'.json'.length), entry);
  }
  return entries;
}

/** Makes `holder` the one instance with the kept sign-ins and returns them, by provider. While another instance
 *  holds them, returns none and why, and `holder` holds nothing. */
async function claimCarriedAuth({ devProfileDir, trustedRoot, holder }) {
  const store = await ensureCarryStore(trustedRoot, devProfileDir);
  return withCarryLock(store, async () => {
    const heldBy = await carryHeldBy(trustedRoot, store);
    if (heldBy) return { entries: new Map(), heldBy: `the kept sign-ins in ${store} are in use: ${heldBy}` };
    const entries = await readCarriedEntries(trustedRoot, store);
    await writePrivateJson(join(store, HOLDER_FILE), holder);
    return { entries, heldBy: null };
  });
}

/** The kept roster's pool with the carried accounts merged in by id. */
function mergePool(kept, carried) {
  if (!isPlainObject(kept)) return carried;
  const accounts = Array.isArray(kept.accounts) ? [...kept.accounts] : [];
  for (const row of Array.isArray(carried.accounts) ? carried.accounts : []) {
    const at = accounts.findIndex((account) => account?.id === row?.id);
    if (at >= 0) accounts[at] = row;
    else if (accounts.length < MAX_ACCOUNTS) accounts.push(row);
  }
  const selectedId = accounts.some((row) => row?.id === kept.selectedId) ? kept.selectedId : carried.selectedId;
  return { ...kept, accounts, selectedId };
}

/** Writes the kept sign-ins into the instance, replacing the kept profile's copy of the same file, and merges their
 *  accounts into its roster. Returns where each credential file came from. */
async function applyCarriedAuth(dataDir, entries, kept) {
  const seeded = Object.fromEntries(kept.map((label) => [label, 'kept']));
  for (const [provider, entry] of entries) {
    for (const [rel, credential] of Object.entries(entry.files)) {
      if (credentialProvider(rel) !== provider) continue;
      const destination = join(dataDir, ...rel.split('/'));
      await mkdir(dirname(destination), { recursive: true });
      await writeFile(destination, JSON.stringify(credential), { mode: 0o600 });
      seeded[rel] = 'carry';
    }
  }
  const pools = [...entries].filter(([, entry]) => isPlainObject(entry.pool));
  if (pools.length) {
    const rosterPath = join(dataDir, POOL_FILE);
    const copied = await readFile(rosterPath, 'utf8')
      .then(JSON.parse)
      .catch(() => null);
    // The core reads any other roster as damaged.
    const roster =
      isPlainObject(copied) && copied.version === 1 && isPlainObject(copied.providers)
        ? copied
        : { version: 1, providers: {} };
    for (const [provider, entry] of pools)
      roster.providers[provider] = mergePool(roster.providers[provider], entry.pool);
    await writeFile(rosterPath, JSON.stringify(roster, null, 2), { mode: 0o600 });
  }
  return seeded;
}

/** Every start: claims the kept sign-ins for `holder` and writes them into the instance; with `copyAuth`, the kept
 *  profile's sign-ins are copied first as --copy-auth does, and the kept ones replace the same files. `seeded` is null
 *  when another instance holds them: this one then holds and saves nothing. */
export async function seedInstanceAuth(
  dataDir,
  {
    devProfileDir = persistentDevProfileDir('default'),
    trustedRoot = devTrustedRoot(devProfileDir),
    ttlMs = DEFAULT_TTL_MS,
    holder,
    copyAuth = false,
  }
) {
  const { entries, heldBy } = await claimCarriedAuth({ devProfileDir, trustedRoot, holder });
  const skip = new Set();
  for (const [provider, entry] of entries) {
    for (const rel of Object.keys(entry.files)) if (credentialProvider(rel) === provider) skip.add(rel);
  }
  const copied = copyAuth
    ? await copyDevAuth(dataDir, { devProfileDir, trustedRoot, ttlMs, skip, required: !entries.size })
    : [];
  const seeded = await applyCarriedAuth(dataDir, entries, copied);
  // A sign-in sets its provider `enabled` (ai_account/admin.rs); an entry saved before configs were kept says nothing else.
  const providerConfigs = Object.fromEntries(
    [...entries].map(([provider, entry]) => [provider, isPlainObject(entry.config) ? entry.config : { enabled: true }])
  );
  // A developer-only provider can only be signed in to with its option on, so an entry that did not record it had it on.
  const developerOptions = Object.fromEntries(
    [...entries]
      .filter(([provider]) => DEVELOPER_OPTION[provider])
      .map(([provider, entry]) => [
        DEVELOPER_OPTION[provider],
        typeof entry.developer === 'boolean' ? entry.developer : true,
      ])
  );
  return {
    copied,
    carried: [...entries.keys()],
    seeded: heldBy ? null : seeded,
    heldBy,
    providerConfigs,
    developerOptions,
  };
}

/** Puts each kept provider's config, as its sign-in left it, into the instance config under agent.providers, and the
 *  developer options of the developer-only ones under agent.developer. */
export async function restoreProviderConfig(dataDir, providerConfigs, developerOptions = {}) {
  if (!Object.keys(providerConfigs).length && !Object.keys(developerOptions).length) return;
  const file = join(dataDir, CONFIG_FILE);
  const read = await readJson(file);
  const config = isPlainObject(read) ? read : {};
  const agent = isPlainObject(config.agent) ? config.agent : {};
  const providers = isPlainObject(agent.providers) ? { ...agent.providers } : {};
  for (const [provider, entry] of Object.entries(providerConfigs)) {
    providers[provider] = { ...(isPlainObject(providers[provider]) ? providers[provider] : {}), ...entry };
  }
  const developer = { ...(isPlainObject(agent.developer) ? agent.developer : {}), ...developerOptions };
  config.agent = { ...agent, providers, ...(Object.keys(developer).length ? { developer } : {}) };
  await writeFile(file, JSON.stringify(config, null, 2));
}

/** The instance's provider credential files, by provider; any link or unreadable file throws. */
async function instanceCredentials(trustedRoot, dataDir) {
  await lstatTrusted(trustedRoot, dataDir);
  const rels = (await readDevDir(dataDir)).filter((name) => credentialProvider(name));
  const accountsDir = join(dataDir, 'provider-accounts');
  if (await lstatTrusted(trustedRoot, accountsDir, { optional: true })) {
    for (const provider of (await readDevDir(accountsDir)).filter((name) => ACCOUNT_PROVIDER_DIR.test(name))) {
      const stat = await lstatTrusted(trustedRoot, join(accountsDir, provider));
      if (!stat.isDirectory()) continue;
      for (const entry of await readDevDir(join(accountsDir, provider))) {
        const rel = `provider-accounts/${provider}/${entry}`;
        if (credentialProvider(rel)) rels.push(rel);
      }
    }
  }
  const byProvider = new Map();
  for (const rel of rels) {
    const path = join(dataDir, ...rel.split('/'));
    await assertDevFile(trustedRoot, path);
    const credential = await readTrustedJson(path, `The instance's ${rel}`);
    const provider = credentialProvider(rel);
    byProvider.set(provider, { ...byProvider.get(provider), [rel]: credential });
  }
  return byProvider;
}

/** True for the lease of an instance started before sign-ins were kept by default: it holds no claim, and its stop
 *  adopts its sign-ins when no instance holds the kept ones. */
export const startedUnkept = (lease) => !('authCarry' in lease) && typeof lease.startedAt === 'string';

/** The write-back at a stop. The holder's sign-ins (those it was handed and those made in it), with the roster
 *  accounts they belong to, replace the kept ones, and its claim ends; the kept profile's --copy-auth copies stay
 *  behind. An instance started before this adds its sign-ins per provider, unless another instance holds them. An
 *  instance that no longer holds writes nothing. */
export async function carryAuthOut(root, lease, devProfileDir) {
  const trustedRoot = devTrustedRoot(devProfileDir);
  const adopt = startedUnkept(lease);
  const store = carryStoreDir(devProfileDir);
  if (!adopt && !(await lstatTrusted(trustedRoot, store, { optional: true }))) return [];
  if (adopt) await ensureCarryStore(trustedRoot, devProfileDir);
  return withCarryLock(store, async () => {
    const holder = { root: resolve(root), name: lease.name, startedAt: lease.startedAt };
    if (adopt ? await carryHeldBy(trustedRoot, store) : !sameHolder(await readHolder(trustedRoot, store), holder)) {
      return [];
    }
    const fromKeptProfile = adopt
      ? (rel) => existsSync(join(devProfileDir, 'data', ...rel.split('/')))
      : (rel) => lease.authCarry.seeded[rel] === 'kept';
    const previous = await readCarriedEntries(trustedRoot, store);
    const instanceTrust = instancesDir(root);
    const dataDir = join(lease.instanceDir, 'profile', 'data');
    if (adopt && !(await lstatTrusted(instanceTrust, dataDir, { optional: true }))) return [];
    const found = await instanceCredentials(instanceTrust, dataDir);
    const readInstanceJson = async (file) => {
      const path = join(dataDir, file);
      if (!(await lstatTrusted(instanceTrust, path, { optional: true }))) return null;
      await assertDevFile(instanceTrust, path);
      return readTrustedJson(path, `The instance's ${file}`);
    };
    const roster = await readInstanceJson(POOL_FILE);
    const agentConfig = (await readInstanceJson(CONFIG_FILE))?.agent;
    const configured = agentConfig?.providers;
    const saved = [];
    for (const [provider, files] of found) {
      const own = Object.fromEntries(
        Object.entries(files).filter(([rel, credential]) => hasRefreshToken(credential) || !fromKeptProfile(rel))
      );
      if (!Object.keys(own).length) continue;
      const ids = new Set(Object.keys(own).map(accountIdOf));
      const pool = roster?.providers?.[provider];
      // An adopting instance adds to the kept entry; the holder's own entry replaces it.
      const earlier = adopt ? previous.get(provider) : undefined;
      const record = { files: { ...earlier?.files, ...own }, savedAt: new Date().toISOString() };
      // What the sign-in wrote to the config; an entry saved before configs were kept keeps none until one is written.
      const config = isPlainObject(configured?.[provider]) ? configured[provider] : previous.get(provider)?.config;
      if (isPlainObject(config)) record.config = config;
      const option = DEVELOPER_OPTION[provider];
      const developer = option && agentConfig?.developer?.[option];
      if (typeof developer === 'boolean') record.developer = developer;
      else if (typeof previous.get(provider)?.developer === 'boolean')
        record.developer = previous.get(provider).developer;
      if (isPlainObject(pool) && Array.isArray(pool.accounts)) {
        record.pool = {
          ...pool,
          accounts: pool.accounts.filter((row) => ids.has(row?.id)),
          selectedId: ids.has(pool.selectedId) ? pool.selectedId : undefined,
        };
        if (isPlainObject(earlier?.pool)) {
          record.pool = {
            ...mergePool(earlier.pool, record.pool),
            selectedId: record.pool.selectedId ?? earlier.pool.selectedId,
          };
        }
      } else if (earlier?.pool) record.pool = earlier.pool;
      await writePrivateJson(join(store, `${provider}.json`), record);
      saved.push(provider);
    }
    if (adopt) return saved;
    for (const file of await readDevDir(store)) {
      if (CARRY_ENTRY.test(file) && file !== HOLDER_FILE && !saved.includes(file.slice(0, -'.json'.length))) {
        await rm(join(store, file), { force: true });
      }
    }
    await rm(join(store, HOLDER_FILE), { force: true });
    return saved;
  });
}
