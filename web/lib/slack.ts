/** Slack opens its MCP server only to Marketplace apps and to a workspace's own apps, so other workspaces make their own. */
import type { Permission } from "./connect";

/** Slack's form for a new app, filled in with what `permissions` need. */
export function slackAppLink(permissions: Permission[], callback: string): string {
  const manifest = {
    display_information: { name: "Silicon Connect", description: "Connect your Slack account to Silicon Connect and choose what each Silicon may do with it." },
    oauth_config: { redirect_urls: [callback], scopes: { user: [...new Set(permissions.flatMap(item => item.scopes))].sort() } },
    settings: { org_deploy_enabled: false, socket_mode_enabled: false, token_rotation_enabled: false, is_mcp_enabled: true },
  };
  return `https://api.slack.com/apps?new_app=1&manifest_json=${encodeURIComponent(JSON.stringify(manifest))}`;
}
