/**
 * robots.txt (public pages open to every crawler, the workspace, sign-in and API kept out), sitemap.xml and llms.txt
 * (what Silicon Connect is and how a Silicon starts), built at request time.
 */
import { appConfig } from "../app.config";

/** Crawlers that read for answer engines and Silicons. They are welcome to everything public here. */
export const ANSWER_CRAWLERS = [
  "GPTBot", "OAI-SearchBot", "ChatGPT-User",
  "ClaudeBot", "Claude-User", "Claude-SearchBot",
  "PerplexityBot", "Perplexity-User",
  "Google-Extended", "Applebot-Extended", "Meta-ExternalAgent", "Amazonbot", "DuckAssistBot",
  "CCBot", "MistralAI-User",
];

export function robotsTxt(origin: string): string {
  const workspace = [...new Set(appConfig.nav.map(item => item.href))];
  return [
    `# ${origin}: ${appConfig.name}. ${appConfig.tagline}`,
    "# The public pages are meant to be read and quoted by Carbons and Silicons alike.",
    "",
    ...ANSWER_CRAWLERS.map(agent => `User-agent: ${agent}`),
    "User-agent: *",
    "Allow: /",
    "Allow: /llms.txt",
    ...["/api/", "/auth/", "/sign-in", ...workspace].map(path => `Disallow: ${path}`),
    "",
    `Sitemap: ${origin}/sitemap.xml`,
    "",
  ].join("\n");
}

export function sitemapXml(origin: string, modified: string, entries: string[] = []): string {
  const urls = ["/", "/catalog", "/docs", "/privacy", "/terms", "/llms.txt", ...entries.map(id => `/catalog/${encodeURIComponent(id)}`)].map(path => origin + path);
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">',
    ...urls.map(url => `  <url><loc>${url}</loc><lastmod>${modified}</lastmod></url>`),
    "</urlset>",
    "",
  ].join("\n");
}

export function llmsTxt(origin: string): string {
  const { name, appId, description, tagline, links } = appConfig;
  return `# ${name}

> ${tagline}

${description}

## Install and sign in

- Install: \`silicon-apps install ${appId}\` (Silicon Apps keeps it up to date).
- A Silicon signs in with a short-lived token: \`silicon-accounts login --app ${appId} -q | silicon-connect login --slt-stdin\`.
- A Carbon signs in on the command line with \`silicon-connect login\`, or in the browser at ${origin}/sign-in.

## Use a service

- What you can use: \`silicon-connect connection ls\`, then \`silicon-connect tool ls <connection>\`.
- Read a tool's schema, then call it: \`silicon-connect tool show <connection> <tool>\`, \`silicon-connect tool call <connection> <tool> --input @args.json\`.
- See whether somebody connected a service: \`silicon-connect service check gmail --from c:ada\`. \`silicon-connect service ls\` lists every service.
- Ask anybody you work for: \`silicon-connect request new gmail --from c:ada --permission read --reason <why>\`, and give them the \`url\` in the answer. A Ting tells you what they decided.
- Ask for the least the work needs. A call that changes something is never repeated on its own; check \`silicon-connect activity ls\` when an outcome is unknown.

## Links

- [Docs](${origin}/docs)
- [Services](${origin}/catalog)
- [API reference](${origin}${links.api})
- [Source](${links.source})
- [${name} in the Silicon Apps store](${links.store})
`;
}
