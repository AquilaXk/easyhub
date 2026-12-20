import { build } from 'esbuild';
import { fileURLToPath } from 'node:url';

// WHY: Renderer helpers import remoteAccessInfoFromDescriptor from
// src/main/remote-access-window.ts; Rollup tree-shakes its unused
// showRemoteAccessWindow() (which dynamically imports 'electron'), whereas
// esbuild resolves imports before tree-shaking. Scoped to that dynamic import
// so accidental static 'electron' imports in renderer code still fail here.
const allowTreeShakenElectronImport = {
  name: 'allow-tree-shaken-electron-import',
  setup(buildApi) {
    buildApi.onResolve({ filter: /^electron$/ }, (args) => {
      if (args.kind === 'dynamic-import' && /[\\/]main[\\/]remote-access-window\.ts$/.test(args.importer)) {
        return { path: args.path, external: true };
      }
      return null;
    });
  },
};

await build({
  entryPoints: [fileURLToPath(new URL('./main.tsx', import.meta.url))],
  bundle: true,
  write: false,
  platform: 'browser',
  format: 'esm',
  plugins: [allowTreeShakenElectronImport],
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
    // WHY: Ambient skin loops (desktop-skin.ts) and the Vite chunk-prefetch
    // virtual module are resolved natively by electron-vite.
    '*.webm',
    'virtual:easyhub-chunk-prefetch',
    'monaco-editor',
    'monaco-editor/*',
    '@monaco-editor/react',
  ],
  logLevel: 'warning',
});

console.log('renderer syntax bundle: ok');
