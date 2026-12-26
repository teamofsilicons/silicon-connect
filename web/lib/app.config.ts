/** The site's name, addresses and sections. Bundled into the browser: no secrets. */
import { Activity, Building2, Inbox, KeyRound, LayoutGrid, Monitor, Package, Plug, Settings2, ShieldCheck, Stamp, type LucideIcon } from "lucide-react";

export interface NavItem {
  href: string;
  label: string;
  icon: LucideIcon;
  /** The sidebar's second group. */
  build?: boolean;
  /** Shown only to the accounts that run Silicon Connect. */
  admin?: boolean;
  keywords: string[];
}

export const appConfig = {
  appId: "silicon-connect",
  name: "Silicon Connect",
  tagline: "Connect your services once. Decide who uses them.",
  description:
    "Connect Gmail, Notion, GitHub and more with one press. Any Silicon can ask to use them; you allow or refuse, and change your mind at any time.",
  home: "/connections",
  nav: [
    { href: "/connections", label: "Services", icon: Plug, keywords: ["connect", "gmail", "github", "connections", "mcp", "home"] },
    { href: "/requests", label: "Requests", icon: Inbox, keywords: ["approve", "reject", "permission", "ask"] },
    { href: "/access", label: "Permissions", icon: ShieldCheck, keywords: ["access", "who", "share", "revoke"] },
    { href: "/organizations", label: "Organization", icon: Building2, keywords: ["team", "admin", "company", "work"] },
    { href: "/activity", label: "Activity", icon: Activity, keywords: ["calls", "history", "log"] },
    { href: "/directory", label: "More MCPs", icon: LayoutGrid, build: true, keywords: ["community", "catalog", "browse", "address", "directory"] },
    { href: "/mine", label: "My MCPs", icon: Package, build: true, keywords: ["publish", "release", "public"] },
    { href: "/hosts", label: "Hosts", icon: Monitor, build: true, keywords: ["local", "machine", "daemon"] },
    { href: "/admin", label: "Admin", icon: KeyRound, build: true, admin: true, keywords: ["keys", "oauth", "services", "waiting"] },
    { href: "/review", label: "Review", icon: Stamp, build: true, admin: true, keywords: ["release", "approve"] },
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
export const sectionFor = (pathname: string) => {
  const path = pathname.replace(/^\/services(?=\/|$)/, "/connections").replace(/^\/confirmations(?=\/|$)/, "/requests");
  return appConfig.nav.find(item => path === item.href || path.startsWith(`${item.href}/`));
};
