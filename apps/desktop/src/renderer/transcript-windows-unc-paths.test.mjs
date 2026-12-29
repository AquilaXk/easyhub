import assert from 'node:assert/strict';
import test from 'node:test';
import React, { act } from 'react';
import { installTestDom } from './test-support/test-dom.mjs';

const { isLocalMarkdownLink, isUncPath, safeMarkdownUrl } = await import('./markdown-url.ts');
const { parseMarkdownToHast } = await import('./markdown-ast.ts');
const { verifyLocalLink } = await import('./local-link-resolver.ts');
const { richMarkdownImagePath } = await import('./rich-markdown/rich-markdown-links.ts');
const { default: MarkdownBody } = await import('./MarkdownBody.tsx');
const { MarkdownOpenFileContext, MarkdownProjectContext } = await import('./MarkdownLink.tsx');

const CopyControl = () => null;

test('isUncPath classifies UNC network paths accurately without misclassifying drive or protocol-relative URLs', () => {
  assert.equal(isUncPath('\\\\fileserver\\share\\docs\\report.pdf'), true);
  assert.equal(isUncPath('\\\\10.0.0.5\\public\\notes.txt'), true);
  assert.equal(isUncPath('file://fileserver/share/docs/report.docx'), true);
  assert.equal(isUncPath('file:///C:/Users/alice/report.pdf'), false);
  assert.equal(isUncPath('file://localhost/C:/Users/alice/report.pdf'), false);
  assert.equal(isUncPath('C:\\Users\\alice\\report.pdf'), false);
  assert.equal(isUncPath('//cdn.example.com/script.js'), false);

  assert.equal(isLocalMarkdownLink('\\\\fileserver\\share\\docs\\report.pdf'), true);
  assert.equal(isLocalMarkdownLink('//cdn.example.com/script.js'), false);
  assert.equal(
    safeMarkdownUrl('\\\\fileserver\\share\\docs\\report.pdf', 'href'),
    '\\\\fileserver\\share\\docs\\report.pdf'
  );
  assert.equal(richMarkdownImagePath('\\\\fileserver\\share\\diagram.png', 'docs/spec.md'), null);
});

test('Windows paths preserve backslashes across CommonMark escapable characters and linkify paths with spaces', () => {
  const md = [
    'Open C:\\Users\\alice\\_draft\\my_report.pdf and check it.',
    'Also inspect C:\\Users\\Alice Smith\\My Documents\\Q1 Report.pdf:42 next.',
    'Network path: \\\\fileserver\\team_share\\_archive\\spec.docx here.',
  ].join('\n\n');

  const ast = parseMarkdownToHast(md);
  const links = [];
  const collectLinks = (node) => {
    if (node.type === 'element' && node.tagName === 'a') {
      const text = (node.children || []).map((c) => c.value || '').join('');
      links.push({ href: node.properties?.href, text });
    }
    for (const child of node.children || []) collectLinks(child);
  };
  collectLinks(ast);

  assert.equal(links.length, 3);
  assert.equal(links[0].href, 'C:\\Users\\alice\\_draft\\my_report.pdf');
  assert.equal(links[0].text, 'C:\\Users\\alice\\_draft\\my_report.pdf');
  assert.equal(links[1].href, 'C:\\Users\\Alice Smith\\My Documents\\Q1 Report.pdf:42');
  assert.equal(links[1].text, 'C:\\Users\\Alice Smith\\My Documents\\Q1 Report.pdf:42');
  assert.equal(links[2].href, '\\\\fileserver\\team_share\\_archive\\spec.docx');
  assert.equal(links[2].text, '\\\\fileserver\\team_share\\_archive\\spec.docx');
});

test('verifyLocalLink refuses to auto-probe UNC paths', async (t) => {
  const { dom } = installTestDom(t, { rootId: 'root' });
  let probed = 0;
  dom.window.easyhubDesktop = {
    statProjectFile: async () => {
      probed += 1;
      return { size: 1, mtimeMs: 1 };
    },
    resolveLocalPaths: async () => {
      probed += 1;
      return [];
    },
    searchProjectFiles: async () => {
      probed += 1;
      return [];
    },
  };
  await assert.rejects(
    verifyLocalLink('C:/Project', '\\\\fileserver\\share\\secret.docx'),
    (error) => error?.code === 'UNC_CLICK_ONLY'
  );
  assert.equal(probed, 0, 'verifyLocalLink must never probe UNC network paths');
});

test('UNC path links never auto-probe on mount, hover, or focus and open ONLY on explicit user click', async (t) => {
  const { dom, root } = installTestDom(t, { rootId: 'root' });
  const calls = [];
  const opened = [];
  dom.window.easyhubDesktop = {
    statProjectFile: async (...args) => {
      calls.push(['stat', ...args]);
      return { size: 10, mtimeMs: 1 };
    },
    searchProjectFiles: async (...args) => {
      calls.push(['search', ...args]);
      return [];
    },
    previewDocumentPages: async (...args) => {
      calls.push(['prefetch', ...args]);
      return [];
    },
    resolveLocalPaths: async (paths) => {
      calls.push(['resolve', ...paths]);
      return [
        {
          absolutePath: paths[0],
          projectPath: '\\\\fileserver\\share',
          relPath: 'docs/report.docx',
          dir: false,
        },
      ];
    },
    openLocalFileLink: async (...args) => {
      calls.push(['openLocal', ...args]);
      return 'file';
    },
  };

  await act(async () => {
    root.render(
      React.createElement(
        MarkdownProjectContext.Provider,
        { value: 'C:/Project' },
        React.createElement(
          MarkdownOpenFileContext.Provider,
          { value: (...args) => opened.push(args) },
          React.createElement(MarkdownBody, {
            text: 'Check \\\\fileserver\\share\\docs\\report.docx or [share doc](file://fileserver/share/docs/report.docx).',
            copyControl: CopyControl,
          })
        )
      )
    );
  });

  const anchors = [...dom.window.document.querySelectorAll('a')];
  assert.equal(anchors.length, 2, 'both UNC paths render as clickable links without pending verification');
  assert.equal(anchors[0].getAttribute('data-unc-path'), 'true');
  assert.equal(anchors[1].getAttribute('data-unc-path'), 'true');

  // Hover, pointer enter, and keyboard focus must trigger ZERO network/filesystem probes or prefetches.
  for (const anchor of anchors) {
    await act(async () => {
      anchor.dispatchEvent(new dom.window.MouseEvent('mouseover', { bubbles: true }));
      const pe = new dom.window.MouseEvent('pointerover', { bubbles: true });
      Object.defineProperty(pe, 'pointerType', { value: 'mouse' });
      anchor.dispatchEvent(pe);
      anchor.dispatchEvent(new dom.window.FocusEvent('focus', { bubbles: true }));
    });
  }
  assert.deepEqual(calls, [], 'mount, hover, and focus must perform zero probes/prefetches for UNC paths');

  // Explicit user click resolves and opens the UNC file.
  await act(async () => {
    anchors[0].dispatchEvent(new dom.window.MouseEvent('click', { bubbles: true, cancelable: true, button: 0 }));
  });
  assert.equal(calls.filter((c) => c[0] === 'resolve').length, 1, 'explicit click resolves UNC path');
  assert.equal(opened.length, 1, 'explicit click opens resolved UNC file');
});
