export interface NavEntry {
  label: string;
  href: string;
  glyph: string;
}

export interface NavSection {
  label: string;
  entries: NavEntry[];
  footerLink?: { label: string; href: string };
}

export interface HeaderNavigation {
  quickStartLink: { label: string; href: string };
  navSections: NavSection[];
}

// Minimal 24x24 stroke icons for dropdown menu tiles.
export const NAV_GLYPHS = {
  bolt: 'M13 2 3 14h9l-1 8 10-12h-9l1-8Z',
  bulb: 'M12 2a7 7 0 0 0-4 12.7V17a1 1 0 0 0 1 1h6a1 1 0 0 0 1-1v-2.3A7 7 0 0 0 12 2ZM9 21h6',
  chart: 'M3 3v18h18M7 15l4-4 3 3 5-6',
  search: 'M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16Zm10 2-4.35-4.35',
  wand: 'm15 4-1 1 4 4 1-1a2.83 2.83 0 1 0-4-4ZM11 8 3 16v5h5l8-8',
  branch: 'M6 3v12M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM18 9a9 9 0 0 1-9 9',
  code: 'M16 18l6-6-6-6M8 6l-6 6 6 6',
  signal: 'M5 12.55a11 11 0 0 1 14.08 0M1.42 9a16 16 0 0 1 21.16 0M8.53 16.11a6 6 0 0 1 6.95 0M12 20h.01',
  video:
    'm16 13 5.22 3.48a.5.5 0 0 0 .78-.42V7.94a.5.5 0 0 0-.76-.43L16 10.5M4 6h10a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2Z',
  screen: 'M2 4h20v12H2Zm6 16h8m-4-4v4',
  terminal: 'M4 17l6-6-6-6M12 19h8',
  shield: 'M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10Z',
  shieldCheck: 'M12 3l8 4v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V7l8-4Zm-2 9 2 2 4-4',
  clock: 'M12 6v6l4 2M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20Z',
  sliders: 'M20 7h-9M14 17H5M17 20a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM7 10a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z',
  checkBox: 'M9 11l3 3L22 4M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11',
} as const;

export function buildHeaderNavigation(baseUrl: string): HeaderNavigation {
  return {
    quickStartLink: {
      label: 'Get Started',
      href: `${baseUrl}getting-started/`,
    },
    navSections: [
      {
        label: 'User Guide',
        entries: [
          {
            label: 'Installation & setup',
            href: `${baseUrl}user-guide/installation-and-setup/`,
            glyph: NAV_GLYPHS.bolt,
          },
          {
            label: 'Models & Google agy acp',
            href: `${baseUrl}user-guide/models-and-providers/`,
            glyph: NAV_GLYPHS.bulb,
          },
          {
            label: 'Conversations & goals',
            href: `${baseUrl}user-guide/conversations-and-goals/`,
            glyph: NAV_GLYPHS.chart,
          },
          {
            label: 'Harness, skills & MCP',
            href: `${baseUrl}user-guide/harness-workflows-skills-mcp/`,
            glyph: NAV_GLYPHS.sliders,
          },
          {
            label: 'Browser, terminal & worktrees',
            href: `${baseUrl}user-guide/browser-visualize-terminal-worktrees/`,
            glyph: NAV_GLYPHS.screen,
          },
          {
            label: 'Storage, security & relay',
            href: `${baseUrl}user-guide/storage-security-remote-relay/`,
            glyph: NAV_GLYPHS.shield,
          },
          {
            label: 'Shortcuts & troubleshooting',
            href: `${baseUrl}user-guide/shortcuts-and-troubleshooting/`,
            glyph: NAV_GLYPHS.checkBox,
          },
          {
            label: '한국어 사용자 가이드',
            href: `${baseUrl}ko/user-guide/installation-and-setup/`,
            glyph: NAV_GLYPHS.wand,
          },
        ],
      },
      {
        label: 'Guides',
        entries: [
          { label: 'Auto reasoning effort', href: `${baseUrl}guides/auto-reasoning-effort/`, glyph: NAV_GLYPHS.bulb },
          { label: 'Context efficiency', href: `${baseUrl}guides/context-efficiency/`, glyph: NAV_GLYPHS.chart },
          { label: 'Context inspection', href: `${baseUrl}guides/context-inspection/`, glyph: NAV_GLYPHS.search },
          { label: 'Code tidy', href: `${baseUrl}guides/code-tidy/`, glyph: NAV_GLYPHS.wand },
          { label: 'Git & GitHub', href: `${baseUrl}guides/git-github-integration/`, glyph: NAV_GLYPHS.branch },
          { label: 'Dynamic language servers', href: `${baseUrl}guides/language-servers/`, glyph: NAV_GLYPHS.code },
        ],
        footerLink: {
          label: 'Explore all docs',
          href: `${baseUrl}#docs-map`,
        },
      },
      {
        label: 'Remote',
        entries: [
          { label: 'Direct transport', href: `${baseUrl}remote/remote-transport/`, glyph: NAV_GLYPHS.signal },
          { label: 'Live view over WebRTC', href: `${baseUrl}remote/remote-webrtc/`, glyph: NAV_GLYPHS.video },
          { label: 'Whole-PC screen source', href: `${baseUrl}remote/remote-screen/`, glyph: NAV_GLYPHS.screen },
          { label: 'SSH servers', href: `${baseUrl}remote/ssh-remote/`, glyph: NAV_GLYPHS.terminal },
        ],
      },
      {
        label: 'Computer Use',
        entries: [
          {
            label: 'Reliability & authorization',
            href: `${baseUrl}computer-use/computer-use-reliability/`,
            glyph: NAV_GLYPHS.shield,
          },
          {
            label: 'Execution boundaries',
            href: `${baseUrl}computer-use/computer-use-execution-policy/`,
            glyph: NAV_GLYPHS.shieldCheck,
          },
          {
            label: 'User wait & quiet resume',
            href: `${baseUrl}computer-use/computer-use-user-wait/`,
            glyph: NAV_GLYPHS.clock,
          },
        ],
      },
      {
        label: 'Reference',
        entries: [
          { label: 'Development & config', href: `${baseUrl}reference/development/`, glyph: NAV_GLYPHS.sliders },
          { label: 'Testing', href: `${baseUrl}reference/testing/`, glyph: NAV_GLYPHS.checkBox },
        ],
      },
    ],
  };
}
