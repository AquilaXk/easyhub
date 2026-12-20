import { build } from 'esbuild';
import { fileURLToPath } from 'node:url';

await build({
  entryPoints: [fileURLToPath(new URL('./main.tsx', import.meta.url))],
  bundle: true,
  write: false,
  platform: 'browser',
  format: 'esm',
  external: [
    'react',
    'react-dom',
    'react-dom/*',
    'react-markdown',
    'remark-gfm',
    'remark-math',
    'rehype-katex',
    'katex',
    'katex/*',
    'lucide-react',
    '@git-diff-view/react',
    '@git-diff-view/react/*',
    '@fontsource-variable/jetbrains-mono',
    '*.css',
    // Vite-only module kinds the electron-vite build resolves natively:
    // `?worker` bundles (monaco workers), `?raw` text imports, image assets
    // and the monaco packages themselves (heavy, syntax-checked by their own
    // package builds).
    '*?worker',
    '*?raw',
    '*.jpg',
    // WHY: Ambient skin loops (desktop-skin.ts) and the Vite chunk-prefetch virtual module
    // are resolved natively by electron-vite; electron is only reached via a dynamic import
    // inside shared main/renderer helpers and is externalized by Vite.
    '*.webm',
    'virtual:easyhub-chunk-prefetch',
    'electron',
    'monaco-editor',
    'monaco-editor/*',
    '@monaco-editor/react',
  ],
  logLevel: 'warning',
});

console.log('renderer syntax bundle: ok');
