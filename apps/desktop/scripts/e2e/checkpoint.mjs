// Content-hash checkpoints for the build steps of a run: a step is skipped only when its input hash equals the marker's
// and every recorded output is still present with the same content hash. Timestamps play no part, so a build tool that
// rewrites a file without changing it neither forces a rebuild nor hides one.
//
// Clean-room implementation; Node built-ins only. The effects (`execute`, `log`) are injected.

import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { lstat, mkdir, readdir, readFile, readlink, rename, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

export const CHECKPOINT_FORMAT = 1;
const HASH_CONCURRENCY = 16;

export const sha256Text = (text) => createHash('sha256').update(text).digest('hex');

export function canonicalJson(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(',')}]`;
  if (value && typeof value === 'object') {
    return `{${Object.keys(value)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`)
      .join(',')}}`;
  }
  return JSON.stringify(value) ?? 'null';
}

export function hashFile(file) {
  return new Promise((resolve, reject) => {
    const hash = createHash('sha256');
    let size = 0;
    createReadStream(file)
      .on('data', (chunk) => {
        size += chunk.length;
        hash.update(chunk);
      })
      .on('error', reject)
      .on('end', () => resolve({ sha256: hash.digest('hex'), size }));
  });
}

async function mapLimit(items, limit, fn) {
  const results = new Array(items.length);
  let next = 0;
  const worker = async () => {
    for (;;) {
      const index = next;
      next += 1;
      if (index >= items.length) return;
      results[index] = await fn(items[index]);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
  return results;
}

/** Content hash of an explicit file list (relative to `root`): per-file sha256, a symlink hashes its target text, a
 *  missing file is recorded as deleted. */
export async function hashFileList(root, relPaths) {
  const sorted = [...relPaths].sort();
  const lines = await mapLimit(sorted, HASH_CONCURRENCY, async (rel) => {
    const abs = join(root, rel);
    let info;
    try {
      info = await lstat(abs);
    } catch (error) {
      if (error?.code === 'ENOENT') return `${rel}\0D`;
      throw error;
    }
    if (info.isSymbolicLink()) return `${rel}\0L\0${await readlink(abs)}`;
    if (info.isDirectory()) return `${rel}\0S`;
    return `${rel}\0F\0${(await hashFile(abs)).sha256}`;
  });
  return sha256Text(lines.join('\n'));
}

/** Content hash of a directory tree; `ignore(relPath, name, isDir)` skips entries. */
export async function hashTree(root, { ignore = () => false } = {}) {
  const files = [];
  const stack = [''];
  while (stack.length > 0) {
    const rel = stack.pop();
    for (const entry of await readdir(rel ? join(root, rel) : root, { withFileTypes: true })) {
      const childRel = rel ? `${rel}/${entry.name}` : entry.name;
      if (ignore(childRel, entry.name, entry.isDirectory())) continue;
      if (entry.isDirectory()) stack.push(childRel);
      else files.push(childRel);
    }
  }
  return { digest: await hashFileList(root, files), fileCount: files.length };
}

/** Hash one declared output. A missing output throws, so a step that "succeeded" without producing it is never recorded. */
export async function describeOutput(spec) {
  try {
    const { sha256, size } = await hashFile(spec.path);
    return { kind: 'file', path: spec.path, size, sha256 };
  } catch (error) {
    if (error?.code === 'ENOENT' || error?.code === 'ENOTDIR') throw new Error(`declared output missing: ${spec.path}`);
    throw error;
  }
}

export class CheckpointStore {
  constructor(dir) {
    this.dir = dir;
  }

  marker(stepId) {
    return join(this.dir, `${stepId}.json`);
  }

  async read(stepId) {
    try {
      const record = JSON.parse(await readFile(this.marker(stepId), 'utf8'));
      if (record?.format !== CHECKPOINT_FORMAT || record.stepId !== stepId || !Array.isArray(record.outputs))
        return null;
      return record;
    } catch {
      return null;
    }
  }

  async write(stepId, record) {
    await mkdir(this.dir, { recursive: true });
    const temp = `${this.marker(stepId)}.tmp`;
    await writeFile(temp, `${JSON.stringify(record, null, 2)}\n`);
    await rename(temp, this.marker(stepId));
  }

  clear(stepId) {
    return rm(this.marker(stepId), { force: true });
  }
}

/** `{ action: 'skip', record }` only when resume is on, the marker matches `inputHash` and every output is unchanged. */
export async function evaluateCheckpoint({ store, stepId, inputHash, resume }) {
  if (!resume) return { action: 'run', reason: 'resume disabled' };
  const record = await store.read(stepId);
  if (!record) return { action: 'run', reason: 'no checkpoint marker' };
  if (record.inputHash !== inputHash) return { action: 'run', reason: 'input hash changed' };
  for (const recorded of record.outputs) {
    let now;
    try {
      now = await describeOutput(recorded);
    } catch (error) {
      return { action: 'run', reason: error.message };
    }
    if (now.sha256 !== recorded.sha256 || now.size !== recorded.size) {
      return { action: 'run', reason: `output changed since marker: ${recorded.path}` };
    }
  }
  return { action: 'skip', record };
}

/** Run `execute` unless a valid checkpoint proves the step already produced identical outputs from identical inputs.
 *  `execute` resolves `{ ok }`; only an ok result is recorded. A stale marker is removed before the step runs. */
export async function runCheckpointed({ store, stepId, descriptor, outputs, resume, log, execute }) {
  const inputHash = sha256Text(canonicalJson({ format: CHECKPOINT_FORMAT, stepId, ...descriptor }));
  const decision = await evaluateCheckpoint({ store, stepId, inputHash, resume });
  if (decision.action === 'skip') {
    log(
      `[skip] ${stepId}: input hash and ${decision.record.outputs.length} output(s) match the marker from ${decision.record.completedAt}`
    );
    return { skipped: true, inputHash };
  }
  log(`[run] ${stepId}: ${decision.reason}`);
  await store.clear(stepId);
  const result = await execute();
  if (!result.ok) return { skipped: false, result, inputHash };
  const described = [];
  for (const spec of outputs) described.push(await describeOutput(spec));
  await store.write(stepId, {
    format: CHECKPOINT_FORMAT,
    stepId,
    inputHash,
    outputs: described,
    completedAt: new Date().toISOString(),
  });
  return { skipped: false, result, inputHash };
}
