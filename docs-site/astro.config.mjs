// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import rehypeBasePath from './src/integrations/rehype-base-path.mjs';
import internalLinks from './src/integrations/internal-links.mjs';

// Canonical GitHub Pages project URL. The site is served under /easyhub, so
// Starlight chrome and Markdown links all emit the /easyhub prefix.
const SITE_ORIGIN = 'https://aquilaxk.github.io';
const BASE_PATH = '/easyhub';
const GITHUB_URL = 'https://github.com/AquilaXk/easyhub';

export default defineConfig({
  site: SITE_ORIGIN,
  base: BASE_PATH,
  trailingSlash: 'ignore',
  // WHY: lightningcss merges animation-timeline into the `animation` shorthand,
  // breaking scroll-driven animations in Chromium.
  vite: { build: { cssMinify: 'esbuild' } },
  markdown: {
    rehypePlugins: [[rehypeBasePath, BASE_PATH]],
  },
  integrations: [
    starlight({
      title: 'EasyHub',
      description:
        'An open-source coding agent for Windows, macOS, and Linux: mixed models, bots, goals, and a full workspace.',
      favicon: '/favicon.svg',
      logo: {
        light: './src/assets/easyhub-logo-light.svg',
        dark: './src/assets/easyhub-logo-dark.svg',
        replacesTitle: true,
      },
      customCss: [
        '@fontsource-variable/geist',
        '@fontsource-variable/geist-mono',
        'wanted-sans/fonts/webfonts/variable/split/WantedSansVariable.css',
        './src/styles/custom.css',
        './src/styles/site-theme.css',
      ],
      components: {
        Header: './src/components/Header.astro',
        PageTitle: './src/components/PageTitle.astro',
      },
      head: [
        { tag: 'meta', attrs: { property: 'og:image', content: `${SITE_ORIGIN}${BASE_PATH}/og.png` } },
        { tag: 'meta', attrs: { property: 'og:image:width', content: '1200' } },
        { tag: 'meta', attrs: { property: 'og:image:height', content: '630' } },
        { tag: 'meta', attrs: { name: 'twitter:card', content: 'summary_large_image' } },
        { tag: 'meta', attrs: { name: 'twitter:image', content: `${SITE_ORIGIN}${BASE_PATH}/og.png` } },
        { tag: 'meta', attrs: { name: 'theme-color', media: '(prefers-color-scheme: light)', content: '#ffffff' } },
        { tag: 'meta', attrs: { name: 'theme-color', media: '(prefers-color-scheme: dark)', content: '#0a0a0a' } },
      ],
      social: [{ icon: 'github', label: 'GitHub', href: GITHUB_URL }],
      editLink: { baseUrl: `${GITHUB_URL}/edit/main/docs-site/` },
      lastUpdated: true,
      sidebar: [
        { label: 'Start here', items: [{ slug: 'getting-started' }] },
        { label: 'User Guide', items: [{ autogenerate: { directory: 'user-guide' } }] },
        { label: '사용자 가이드 (한국어)', items: [{ autogenerate: { directory: 'ko/user-guide' } }] },
        { label: 'Guides', items: [{ autogenerate: { directory: 'guides' } }] },
        { label: 'Remote', items: [{ autogenerate: { directory: 'remote' } }] },
        { label: 'Computer Use', items: [{ autogenerate: { directory: 'computer-use' } }] },
        { label: 'Reference', items: [{ autogenerate: { directory: 'reference' } }] },
      ],
    }),
    internalLinks({ siteOrigin: SITE_ORIGIN, basePath: BASE_PATH }),
  ],
});
