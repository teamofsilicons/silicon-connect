/** The public files built from lib/app.config.ts: robots.txt, the sitemap and the llms.txt stub. */
import assert from "node:assert/strict";
import { test } from "node:test";
import { llmsTxt, robotsTxt, sitemapXml } from "../lib/agent/files";
import { markSvg } from "../lib/brand-svg";

const ORIGIN = "https://connect.example";

test("robots.txt opens the public pages and keeps the workspace, sign-in and the proxy out", () => {
  const text = robotsTxt(ORIGIN);
  assert.match(text, /^# https:\/\/connect\.example: Silicon Connect\./);
  for (const line of ["User-agent: ClaudeBot", "User-agent: *", "Allow: /", "Allow: /llms.txt", "Disallow: /api/", "Disallow: /auth/", "Disallow: /sign-in", "Disallow: /connections", "Disallow: /settings", `Sitemap: ${ORIGIN}/sitemap.xml`]) {
    assert.ok(text.split("\n").includes(line), line);
  }
});

test("the sitemap lists the public pages with their date", () => {
  const xml = sitemapXml(ORIGIN, "2026-10-10", ["a B/1"]);
  assert.match(xml, /^<\?xml version="1\.0" encoding="UTF-8"\?>/);
  assert.ok(xml.includes(`<url><loc>${ORIGIN}/</loc><lastmod>2026-10-10</lastmod></url>`));
  for (const path of ["/catalog", "/docs", "/privacy", "/terms", "/llms.txt", "/catalog/a%20B%2F1"]) assert.ok(xml.includes(`<loc>${ORIGIN}${path}</loc>`), path);
});

test("llms.txt says what the app is, how a Silicon installs it and signs in, and where the docs are", () => {
  const text = llmsTxt(ORIGIN);
  assert.match(text, /^# Silicon Connect\n\n> Connect your services once\. Decide who uses them\.\n/);
  assert.ok(text.includes("`silicon-apps install silicon-connect`"));
  assert.ok(text.includes("`silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin`"));
  assert.ok(text.includes("- [Docs](https://connect.example/docs)"));
  assert.ok(text.includes("- [API reference](https://connect.example/interface-api)"));
  for (const word of ["AI agent", "human", "user account", "Honeycomb", "IAM"]) assert.ok(!text.includes(word), `never "${word}"`);
});

test("the mark is a square and a circle, joined", () => {
  assert.match(markSvg("#FFFFFF"), /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="#FFFFFF"\/>.*<rect .*<rect .*<circle /);
});
