/** The site's name, addresses and sections. Bundled into the browser: no secrets. */
import { Activity, Building2, Inbox, LayoutGrid, Monitor, Package, Plug, Settings2, ShieldCheck, Stamp, type LucideIcon } from "lucide-react";

export interface NavItem {
  href: string;
  label: string;
  icon: LucideIcon;
  /** The sidebar's second group. */
  build?: boolean;
  /** Shown only to the accounts that review public releases. */
  reviewer?: boolean;
  keywords: string[];
}

export const appConfig = {
  appId: "silicon-connect",
  name: "Silicon Connect",
  tagline: "One place for every MCP you use.",
  description:
    "Connect your MCP servers once, decide what every Carbon and Silicon may do with them, and change your mind at any time. For you, your Silicons and your organization.",
  home: "/connections",
  nav: [
    { href: "/connections", label: "Connections", icon: Plug, keywords: ["mcp", "tools", "home"] },
    { href: "/requests", label: "Requests", icon: Inbox, keywords: ["approve", "reject", "permission", "ask"] },
    { href: "/directory", label: "Catalog", icon: LayoutGrid, keywords: ["add", "browse", "gmail", "github", "directory"] },
    { href: "/access", label: "Permissions", icon: ShieldCheck, keywords: ["access", "who", "share", "revoke"] },
    { href: "/organizations", label: "Organization", icon: Building2, keywords: ["team", "admin", "company", "work"] },
    { href: "/activity", label: "Activity", icon: Activity, keywords: ["calls", "history", "log"] },
    { href: "/mine", label: "My MCPs", icon: Package, build: true, keywords: ["publish", "release", "public"] },
    { href: "/hosts", label: "Hosts", icon: Monitor, build: true, keywords: ["local", "machine", "daemon"] },
    { href: "/review", label: "Review", icon: Stamp, build: true, reviewer: true, keywords: ["release", "approve"] },
    { href: "/settings", label: "Settings", icon: Settings2, build: true, keywords: ["ting", "contacts", "notifications"] },
  ] as NavItem[],
  links: {
    api: "https://api.connect.teamofsilicons.com/interface-api",
    source: "https://github.com/teamofsilicons/silicon-connect",
    store: "https://apps.teamofsilicons.com/apps/silicon-connect",
    organizations: "https://organizations.teamofsilicons.com",
    ting: "https://ting.teamofsilicons.com",
    family: "https://teamofsilicons.com",
  },
  signIn: { scopes: ["email"] },
};

/** The section an address belongs to. */
export const sectionFor = (pathname: string) =>
  appConfig.nav.find(item => pathname === item.href || pathname.startsWith(`${item.href}/`));
