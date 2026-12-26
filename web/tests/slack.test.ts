/** The link to Slack's form for an app of somebody's own. */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import type { Definition } from "../lib/connect";
import { slackAppLink } from "../lib/slack";

test("Slack's form asks for every scope in the catalog once, with our callback address and MCP on", () => {
  const catalog = JSON.parse(readFileSync(new URL("../../crates/server/catalog/services.json", import.meta.url), "utf8")) as Definition[] | { services: Definition[] };
  const slack = (Array.isArray(catalog) ? catalog : catalog.services).find(item => item.slug === "slack")!;
  const link = new URL(slackAppLink(slack.permissions, "https://connect.example/oauth/callback"));
  assert.equal(link.origin + link.pathname, "https://api.slack.com/apps");
  assert.equal(link.searchParams.get("new_app"), "1");
  const manifest = JSON.parse(link.searchParams.get("manifest_json")!) as { oauth_config: { redirect_urls: string[]; scopes: { user: string[] } }; settings: { is_mcp_enabled: boolean } };
  const scopes = manifest.oauth_config.scopes.user;
  assert.deepEqual(manifest.oauth_config.redirect_urls, ["https://connect.example/oauth/callback"]);
  assert.deepEqual(new Set(scopes), new Set(slack.permissions.flatMap(item => item.scopes)));
  assert.equal(new Set(scopes).size, scopes.length);
  assert.ok(scopes.includes("chat:write"));
  assert.equal(manifest.settings.is_mcp_enabled, true);
});
