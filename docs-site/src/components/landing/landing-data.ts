import { siAnthropic, siDeepseek, siGoogle, siOllama, siOpenrouter } from 'simple-icons';

// 24x24 geometric outline glyphs plus four-pane Windows fill icon.
export const GLYPHS = {
  plug: 'M12 22v-5M9 8V2M15 8V2M6 8h12l-1 6a5 5 0 0 1-10 0Z',
  bolt: 'M13 2 3 14h9l-1 8 10-12h-9l1-8Z',
  group:
    'M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8Zm13 10v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75',
  layout: 'M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Zm6-2v18M3 9h6',
  bot: 'M12 8V4H8m8 0h-4M4 12a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2Zm11 3h.01M9 15h.01M2 14h2m16 0h2',
  signal: 'M5 12.55a11 11 0 0 1 14.08 0M1.42 9a16 16 0 0 1 21.16 0M8.53 16.11a6 6 0 0 1 6.95 0M12 20h.01',
  monitor: 'M2 4h20v12H2Zm6 16h8m-4-4v4',
  rocket:
    'M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09ZM12 15l-3-3a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.35 22.35 0 0 1-4 2Zm-3-3H4s.55-3.03 2-4c1.62-1.08 5 0 5 0m0 9v5s3.03-.55 4-2c1.08-1.62 0-5 0-5',
  book: 'M4 19.5v-15A2.5 2.5 0 0 1 6.5 2H20v20H6.5a2.5 2.5 0 0 1 0-5H20',
  shield: 'M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10Z',
  code: 'M16 18l6-6-6-6M8 6l-6 6 6 6',
  windows: 'M3 3h8.5v8.5H3Zm9.5 0H21v8.5h-8.5ZM3 12.5h8.5V21H3Zm9.5 0H21V21h-8.5Z',
  download: 'M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3',
} as const;

export type GlyphKey = keyof typeof GLYPHS;

export const supportedProviders: { label: string; brandPath?: string }[] = [
  { label: 'Claude', brandPath: siAnthropic.path },
  { label: 'ChatGPT / OpenAI' },
  { label: 'Google Gemini', brandPath: siGoogle.path },
  { label: 'xAI Grok' },
  { label: 'Muse Code' },
  { label: 'OpenRouter', brandPath: siOpenrouter.path },
  { label: 'DeepSeek', brandPath: siDeepseek.path },
  { label: 'Local GPU', brandPath: siOllama.path },
];

export const quickstartCommands = [
  { command: 'easyhubd exec --provider openai-oauth --model gpt-5.6-sol "fix tests"', comment: 'Single-model run' },
  { command: 'easyhubd exec --web-search --effort high "audit auth token flow"', comment: 'Opt-in web search' },
  { command: 'easyhubd exec --help', comment: 'All flags & providers' },
];

export const automationCommands = [
  {
    command: 'easyhubd exec --provider openai-oauth --model gpt-5.6-sol --effort xhigh "fix tests"',
    comment: 'Clean run',
  },
  { command: 'easyhubd exec --web-search "check Node 24 test runner changes"', comment: 'Opt-in web search' },
];

export interface SitemapColumn {
  heading: string;
  glyph: GlyphKey;
  items: { label: string; href: string }[];
}

export function buildSitemapColumns(baseUrl: string, releasesPageUrl: string, githubUrl: string): SitemapColumn[] {
  return [
    {
      heading: 'Start & User Guide',
      glyph: 'rocket',
      items: [
        { label: 'Getting started', href: `${baseUrl}getting-started/` },
        { label: 'Installation & setup', href: `${baseUrl}user-guide/installation-and-setup/` },
        { label: 'Models & Google agy acp', href: `${baseUrl}user-guide/models-and-providers/` },
        { label: 'Conversations & goals', href: `${baseUrl}user-guide/conversations-and-goals/` },
        { label: 'Harness, skills & MCP', href: `${baseUrl}user-guide/harness-workflows-skills-mcp/` },
        { label: 'Browser, terminal & worktrees', href: `${baseUrl}user-guide/browser-visualize-terminal-worktrees/` },
        { label: 'Storage, security & relay', href: `${baseUrl}user-guide/storage-security-remote-relay/` },
        { label: 'Shortcuts & troubleshooting', href: `${baseUrl}user-guide/shortcuts-and-troubleshooting/` },
        { label: '한국어 사용자 가이드', href: `${baseUrl}ko/user-guide/installation-and-setup/` },
        { label: 'Development & config', href: `${baseUrl}reference/development/` },
        { label: 'Testing', href: `${baseUrl}reference/testing/` },
        { label: 'GitHub Releases', href: releasesPageUrl },
        { label: 'GitHub Discussions', href: `${githubUrl}/discussions` },
      ],
    },
    {
      heading: 'Guides',
      glyph: 'book',
      items: [
        { label: 'Auto reasoning effort', href: `${baseUrl}guides/auto-reasoning-effort/` },
        { label: 'Context efficiency', href: `${baseUrl}guides/context-efficiency/` },
        { label: 'Context inspection', href: `${baseUrl}guides/context-inspection/` },
        { label: 'Code tidy', href: `${baseUrl}guides/code-tidy/` },
        { label: 'File recovery', href: `${baseUrl}guides/file-recovery/` },
        { label: 'Git & GitHub', href: `${baseUrl}guides/git-github-integration/` },
        { label: 'Dynamic language servers', href: `${baseUrl}guides/language-servers/` },
        { label: 'Local HTML previews', href: `${baseUrl}guides/local-page-previews/` },
        { label: 'Memory maintenance', href: `${baseUrl}guides/memory-cycles/` },
        { label: 'Web fetch architecture', href: `${baseUrl}guides/web-fetch/` },
      ],
    },
    {
      heading: 'Remote',
      glyph: 'signal',
      items: [
        { label: 'Direct transport (WebRTC)', href: `${baseUrl}remote/remote-transport/` },
        { label: 'Remote live view', href: `${baseUrl}remote/remote-webrtc/` },
        { label: 'Whole-PC screen source', href: `${baseUrl}remote/remote-screen/` },
        { label: 'SSH servers (KR / EN)', href: `${baseUrl}remote/ssh-remote/` },
      ],
    },
    {
      heading: 'Computer Use',
      glyph: 'shield',
      items: [
        { label: 'Reliability & authorization', href: `${baseUrl}computer-use/computer-use-reliability/` },
        { label: 'Execution boundaries', href: `${baseUrl}computer-use/computer-use-execution-policy/` },
        { label: 'User wait & quiet resume', href: `${baseUrl}computer-use/computer-use-user-wait/` },
      ],
    },
  ];
}
