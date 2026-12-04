// @ts-check
import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import rehypeBasePath from "./src/integrations/rehype-base-path.mjs";

// Canonical GitHub Pages project URL. The site is served under /easyhub, so
// Starlight chrome and Markdown links all emit the /easyhub prefix.
const SITE_ORIGIN = "https://aquilaxk.github.io";
const BASE_PATH = "/easyhub";
const GITHUB_URL = "https://github.com/AquilaXk/easyhub";

export default defineConfig({
  site: SITE_ORIGIN,
  base: BASE_PATH,
  trailingSlash: "ignore",
  markdown: {
    rehypePlugins: [[rehypeBasePath, BASE_PATH]],
  },
  integrations: [
    starlight({
      title: "EasyHub",
      description:
        "An open-source coding agent for Windows, macOS, and Linux: mixed models, bots, goals, and a full workspace.",
      favicon: "/favicon.svg",
      logo: {
        light: "./src/assets/easyhub-logo-light.svg",
        dark: "./src/assets/easyhub-logo-dark.svg",
        replacesTitle: true,
      },
      social: [{ icon: "github", label: "GitHub", href: GITHUB_URL }],
      editLink: { baseUrl: `${GITHUB_URL}/edit/main/docs-site/` },
      sidebar: [
        { label: "Start here", items: [{ slug: "getting-started" }] },
        { label: "Guides", items: [{ autogenerate: { directory: "guides" } }] },
        { label: "Remote", items: [{ autogenerate: { directory: "remote" } }] },
        { label: "Computer Use", items: [{ autogenerate: { directory: "computer-use" } }] },
        { label: "Reference", items: [{ autogenerate: { directory: "reference" } }] },
      ],
    }),
  ],
});
