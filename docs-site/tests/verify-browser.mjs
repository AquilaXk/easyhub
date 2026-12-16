// Runs the browser verification against the built docs site. When DOCS_URL is not set, serves docs-site/dist on
// 127.0.0.1:4330 under the configured base path and spawns browser-verify.mjs against it.
import { spawn } from 'node:child_process';
import { createReadStream, existsSync } from 'node:fs';
import { stat } from 'node:fs/promises';
import { createServer } from 'node:http';
import { extname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const HOST = '127.0.0.1';
const PORT = 4330;
const BASE_PATH = '/easyhub';
const DEFAULT_URL = `http://${HOST}:${PORT}${BASE_PATH}/`;
const distDir = fileURLToPath(new URL('../dist', import.meta.url));
const browserVerify = fileURLToPath(new URL('./browser-verify.mjs', import.meta.url));

const MIME_TYPES = {
  '.avif': 'image/avif',
  '.css': 'text/css; charset=utf-8',
  '.gif': 'image/gif',
  '.html': 'text/html; charset=utf-8',
  '.ico': 'image/x-icon',
  '.jpeg': 'image/jpeg',
  '.jpg': 'image/jpeg',
  '.js': 'text/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.map': 'application/json; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
  '.txt': 'text/plain; charset=utf-8',
  '.wasm': 'application/wasm',
  '.webp': 'image/webp',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.xml': 'application/xml; charset=utf-8',
};

function send(res, status, body, headers = {}) {
  res.writeHead(status, {
    'content-type': 'text/plain; charset=utf-8',
    'content-length': Buffer.byteLength(body),
    ...headers,
  });
  res.end(body);
}

function redirect(res, location) {
  res.writeHead(308, { location, 'content-length': 0 });
  res.end();
}

function mapRequest(rawUrl) {
  let pathname;
  try {
    pathname = decodeURIComponent(new URL(rawUrl, `http://${HOST}`).pathname);
  } catch {
    return null;
  }
  if (pathname === BASE_PATH) return { redirect: `${BASE_PATH}/` };
  if (!pathname.startsWith(`${BASE_PATH}/`)) return null;
  const relativePath = pathname.slice(BASE_PATH.length + 1);
  if (relativePath.includes('\0')) return null;
  const candidate = resolve(distDir, relativePath || '.');
  if (candidate !== distDir && !candidate.startsWith(`${distDir}${sep}`)) return null;
  return { candidate, pathname };
}

async function serveFile(req, res, map) {
  if (req.method !== 'GET' && req.method !== 'HEAD') {
    send(res, 405, 'Method not allowed\n', { allow: 'GET, HEAD' });
    return;
  }
  if (!map) {
    send(res, 404, 'Not found\n');
    return;
  }
  if (map.redirect) {
    redirect(res, map.redirect);
    return;
  }
  const { candidate, pathname } = map;
  const info = await stat(candidate).catch(() => null);
  let target = candidate;
  if (info?.isDirectory()) {
    if (!pathname.endsWith('/')) {
      redirect(res, `${pathname}/`);
      return;
    }
    target = join(candidate, 'index.html');
  } else if (!info) {
    const indexInfo = await stat(join(candidate, 'index.html')).catch(() => null);
    if (indexInfo?.isFile()) {
      redirect(res, `${pathname}/`);
      return;
    }
    send(res, 404, 'Not found\n');
    return;
  }
  const fileInfo = target === candidate ? info : await stat(target).catch(() => null);
  if (!fileInfo?.isFile()) {
    send(res, 404, 'Not found\n');
    return;
  }
  res.writeHead(200, {
    'content-type': MIME_TYPES[extname(target).toLowerCase()] ?? 'application/octet-stream',
    'content-length': fileInfo.size,
    'cache-control': 'no-store',
  });
  if (req.method === 'HEAD') {
    res.end();
    return;
  }
  const stream = createReadStream(target);
  stream.on('error', () => res.destroy());
  stream.pipe(res);
}

async function startServer() {
  if (!existsSync(join(distDir, 'index.html'))) {
    throw new Error(`docs-site/dist is not built at ${distDir}; run the docs-site build first`);
  }
  const server = createServer((req, res) => {
    void serveFile(req, res, mapRequest(req.url ?? '/')).catch(() => {
      if (!res.headersSent) send(res, 500, 'Internal server error\n');
      else res.destroy();
    });
  });
  await new Promise((resolvePromise, reject) => {
    server.once('error', reject);
    server.listen(PORT, HOST, () => {
      server.off('error', reject);
      resolvePromise();
    });
  });
  return server;
}

function runBrowserVerify(docsUrl) {
  const child = spawn(process.execPath, [browserVerify], {
    stdio: 'inherit',
    env: { ...process.env, DOCS_URL: docsUrl },
  });
  return new Promise((resolvePromise, reject) => {
    child.once('error', reject);
    child.once('exit', (code, signal) => resolvePromise({ code, signal }));
  });
}

function closeServer(server) {
  return new Promise((resolvePromise) => {
    server.close(() => resolvePromise());
    server.closeAllConnections?.();
  });
}

try {
  const externalUrl = process.env.DOCS_URL;
  if (externalUrl) {
    const { code, signal } = await runBrowserVerify(externalUrl);
    if (code !== 0) {
      if (signal) console.error(`browser verification stopped by ${signal}`);
      process.exitCode = code ?? 1;
    }
  } else {
    const server = await startServer();
    let exitCode = 1;
    try {
      const { code, signal } = await runBrowserVerify(DEFAULT_URL);
      if (code !== 0) {
        if (signal) console.error(`browser verification stopped by ${signal}`);
        exitCode = code ?? 1;
      } else {
        exitCode = 0;
      }
    } finally {
      await closeServer(server);
    }
    process.exitCode = exitCode;
  }
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
}
