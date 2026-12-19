// Local fixtures for the functional tests: a git repository, canned PDF/Office/image files, and loopback servers.
// Nothing here reaches the network or a real account, so every row that uses one runs the same on any machine.
//
// Clean-room implementation; Node built-ins, plus the repository's own `jszip` for the .docx container.

import { execFileSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';

import JSZip from 'jszip';

export const HELLO_BEFORE = '# Hello\n\nBefore the test.\n';
export const HELLO_AFTER = '# Hello\n\nSaved from the functional test.\n';
const LOOPBACK = '127.0.0.1';
const MAX_BODY_BYTES = 1024 * 1024;

// ---------------------------------------------------------------------------
// Git workspace
// ---------------------------------------------------------------------------

function git(cwd, args) {
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('GIT_')));
  return execFileSync(
    'git',
    [
      '-c',
      'user.name=EasyHub Test',
      '-c',
      'user.email=test@example.invalid',
      '-c',
      'commit.gpgsign=false',
      '-c',
      'core.autocrlf=false',
      ...args,
    ],
    { cwd, env, encoding: 'utf8', windowsHide: true }
  );
}

/** A project folder: `hello.md` committed on `main`, `notes.txt` committed beside it, and nothing modified. */
export async function createWorkspaceFixture(root) {
  await mkdir(root, { recursive: true });
  await writeFile(join(root, 'hello.md'), HELLO_BEFORE);
  await writeFile(join(root, 'notes.txt'), 'plain notes\n');
  git(root, ['init', '-q', '-b', 'main']);
  git(root, ['add', '--', 'hello.md', 'notes.txt']);
  git(root, ['commit', '-q', '-m', 'Add hello and notes']);
  return {
    root,
    helloPath: join(root, 'hello.md'),
    subjects: () => git(root, ['log', '--format=%s']).split('\n').filter(Boolean),
    statusLines: () => git(root, ['status', '--porcelain']).split('\n').filter(Boolean),
  };
}

// ---------------------------------------------------------------------------
// Canned documents
// ---------------------------------------------------------------------------

/** A valid one-page PDF with Helvetica text; offsets of the xref table are computed, not typed. */
export function buildPdf(text = 'EasyHub functional test PDF') {
  const content = `BT /F1 18 Tf 72 720 Td (${text.replace(/[\\()]/g, '\\$&')}) Tj ET`;
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>',
    `<< /Length ${Buffer.byteLength(content)} >>\nstream\n${content}\nendstream`,
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
  ];
  let out = '%PDF-1.4\n';
  const offsets = [];
  objects.forEach((body, index) => {
    offsets.push(Buffer.byteLength(out));
    out += `${index + 1} 0 obj\n${body}\nendobj\n`;
  });
  const xref = Buffer.byteLength(out);
  out += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const offset of offsets) out += `${String(offset).padStart(10, '0')} 00000 n \n`;
  out += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(out, 'latin1');
}

/** A minimal .docx: one paragraph, the three parts Word requires. */
export async function buildDocx(text = 'EasyHub functional test document') {
  const zip = new JSZip();
  zip.file(
    '[Content_Types].xml',
    '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>'
  );
  zip.file(
    '_rels/.rels',
    '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>'
  );
  zip.file(
    'word/document.xml',
    `<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>${text}</w:t></w:r></w:p></w:body></w:document>`
  );
  return zip.generateAsync({ type: 'nodebuffer', compression: 'DEFLATE' });
}

function pngChunk(type, data) {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, 'ascii');
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])), 0);
  return Buffer.concat([head, data, crc]);
}

/** A solid-colour RGB PNG. */
export function buildPng({ width = 8, height = 8, rgb = [220, 40, 40] } = {}) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 2, 0, 0, 0], 8);
  const row = Buffer.concat([Buffer.from([0]), Buffer.from(Array.from({ length: width }, () => rgb).flat())]);
  const raw = Buffer.concat(Array.from({ length: height }, () => row));
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk('IHDR', header),
    pngChunk('IDAT', deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

/** `sample.pdf`, `sample.docx` and `sample.png` in `dir`. Returns their paths. */
export async function createCannedFiles(dir) {
  await mkdir(dir, { recursive: true });
  const files = {
    pdf: join(dir, 'sample.pdf'),
    docx: join(dir, 'sample.docx'),
    png: join(dir, 'sample.png'),
  };
  await writeFile(files.pdf, buildPdf());
  await writeFile(files.docx, await buildDocx());
  await writeFile(files.png, buildPng());
  return files;
}

// ---------------------------------------------------------------------------
// Loopback servers
// ---------------------------------------------------------------------------

function listen(server, port) {
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen({ host: LOOPBACK, port }, () => resolve(server.address().port));
  });
}

function closeServer(server) {
  return new Promise((resolve) => {
    server.closeAllConnections?.();
    server.close(() => resolve());
  });
}

function readBody(request) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    request.on('data', (chunk) => {
      size += chunk.length;
      if (size > MAX_BODY_BYTES) {
        reject(new Error(`request body over ${MAX_BODY_BYTES} bytes`));
        request.destroy();
        return;
      }
      chunks.push(chunk);
    });
    request.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    request.on('error', reject);
  });
}

/** Records every request and answers 200 `{"ok":true}`. A body over 1 MiB is refused with 413 and not recorded. */
export async function startWebhookReceiver({ port = 0 } = {}) {
  const requests = [];
  const server = createServer(async (request, response) => {
    try {
      const body = await readBody(request);
      requests.push({ method: request.method, url: request.url, headers: request.headers, body });
      response.writeHead(200, { 'content-type': 'application/json' }).end('{"ok":true}');
    } catch {
      response.writeHead(413).end();
    }
  });
  const boundPort = await listen(server, port);
  return { url: `http://${LOOPBACK}:${boundPort}/hook`, requests, close: () => closeServer(server) };
}

/** Serves one HTML page with the given title and records the paths it was asked for. */
export async function startLoopbackPage({ title = 'EasyHub Local Test Page', port = 0 } = {}) {
  const requests = [];
  const server = createServer((request, response) => {
    requests.push({ method: request.method, url: request.url });
    response
      .writeHead(200, { 'content-type': 'text/html; charset=utf-8' })
      .end(`<!doctype html><html><head><title>${title}</title></head><body><h1>${title}</h1></body></html>`);
  });
  const boundPort = await listen(server, port);
  return { url: `http://${LOOPBACK}:${boundPort}/`, title, requests, close: () => closeServer(server) };
}
