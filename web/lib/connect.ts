/** Silicon Connect's API as the workspace uses it (docs/openapi.yaml), over the same-origin proxy. */
import { api, seg } from "./client/api";

export interface AccountRef { uuid: string; id: string; kind: string; display_name: string; pfp_url?: string | null; trust?: number | null }
export interface Me extends AccountRef { custodian: AccountRef | null; expires_at: number; reviewer: boolean }
export type AuthMode = "none" | "per-user" | "shared";
export interface ProviderAccount { connected: boolean; account: AccountRef | null; label: string; kind: string }
export interface Connection {
  id: string; name: string; description: string; owner: AccountRef;
  transport: "http" | "stdio"; url: string | null; host_id: string | null; command: string | null; args: string[];
  auth_mode: AuthMode; visibility: string; status: string; can_manage: boolean; access: string;
  allowed_tools: string[] | null; account: ProviderAccount | null; created_at: number; updated_at: number; version: number;
}
export interface ConnectionInput {
  name: string; description: string; transport: "http" | "stdio"; url?: string; host_id?: string; command?: string;
  args: string[]; auth_mode: AuthMode; visibility: string; owner?: string;
}
export interface ToolSummary { name: string; description: string; read_only: boolean | null }
export interface Tool {
  name: string; title?: string; description?: string; inputSchema?: Record<string, unknown>;
  /** Off for everybody, or for the caller. */
  enabled?: boolean;
  /** The caller may run it; false until a manager approves it. */
  approved?: boolean;
  annotations?: { readOnlyHint?: boolean; destructiveHint?: boolean; title?: string };
}
export interface Grant { account: AccountRef; role: "use" | "manage"; tools: string[] | null; created_at: number; created_by: AccountRef | null }
export interface ConnectionAccess { connection_id: string; connection_name: string; owner: AccountRef; visibility: string; grants: Grant[] }
export interface Requestable { id: string; name: string; description: string; owner: AccountRef; tools: ToolSummary[]; allowed_tools: string[] | null }
export interface RequestedTool { tool: string; status: "pending" | "approved" | "rejected"; description: string; read_only: boolean | null }
export interface PermissionRequest {
  id: string; connection_id: string; connection_name: string; owner: AccountRef; requester: AccountRef; tools: RequestedTool[];
  reason: string; status: "pending" | "approved" | "partly_approved" | "rejected" | "cancelled"; note: string;
  decided_by: AccountRef | null; created_at: number; updated_at: number; can_decide: boolean;
}
export interface Template { transport: "http" | "stdio"; url: string | null; command: string | null; args: string[]; auth_mode: AuthMode }
export interface EntryInput { name: string; description: string; category: string; source_url: string | null; template: Template | null }
export interface Release { status: "requested" | "approved" | "rejected"; message: string; note: string; requested_at: number; reviewed_at: number | null; reviewed_by: AccountRef | null; live: boolean }
export interface Entry extends EntryInput {
  id: string; source: "community" | "public" | "personal"; source_revision: string | null; owner: AccountRef | null;
  can_manage: boolean; featured: boolean; release?: Release; version: number; created_at: number; updated_at: number;
}
export interface Organization { org_id: string; name: string; capabilities: { admin: boolean; team_admins: string[] } }
export interface Target { type: "organization" | "team"; id: string; org_id: string; name: string }
export interface WorkContext { account_uuid: string; organizations: Organization[]; groups: string[]; share_targets: Target[] }
export interface Member extends AccountRef { owner: boolean; admin: boolean }
export interface Team { id: string; name: string; members: string[]; admins: string[] }
export interface OrganizationDetail { members: Member[]; teams: Team[] }
export interface Host { id: string; name: string; owner: AccountRef; online: boolean; last_seen: number | null; can_manage: boolean }
export interface Policy { tool: string; account: AccountRef | null; enabled: boolean }
export interface Call {
  id: string; connection_id: string; connection_name: string; caller: AccountRef; execution_account: AccountRef | null;
  method: string; tool_name: string | null; status: string; created_at: number; completed_at: number | null; result: Record<string, unknown> | null;
  error: { code: string; message: string; recovery: string | null; outcome_unknown: boolean } | null;
}
export interface Asset { index: number; name: string; mime_type: string; size: number; source_uri: string | null }
export interface Allowance { account: AccountRef; silicon: AccountRef; created_at: number }

const V = "/api/v1";
const get = async <T>(path: string, query?: Record<string, string>) => (await api.get<{ data: T }>(V + path, { query })).data;
const send = async <T>(method: "post" | "put" | "patch", path: string, body?: unknown) => (await api[method]<{ data: T } | null>(V + path, body))?.data as T;
const drop = (path: string, query?: Record<string, string>) => api.delete(V + path, { query });

async function rpc<T>(connection: string, method: string, params: unknown = {}) {
  return send<{ call_id: string; result: T }>("post", `/connections/${seg(connection)}/mcp`, { method, params, timeout_ms: 60_000 });
}
/** Every page of a discovery list. */
async function listed<T>(connection: string, method: string, key: string): Promise<T[]> {
  const items: T[] = [];
  const seen = new Set<string>();
  let cursor: string | undefined;
  do {
    const { result } = await rpc<Record<string, unknown>>(connection, method, cursor ? { cursor } : {});
    items.push(...((result[key] as T[] | undefined) ?? []));
    cursor = typeof result.nextCursor === "string" ? result.nextCursor : undefined;
    if (cursor && seen.has(cursor)) break;
    if (cursor) seen.add(cursor);
  } while (cursor);
  return items;
}

export const connect = {
  me: () => get<Me>("/me"),
  work: () => get<WorkContext>("/organizations"),
  organization: (org: string) => get<OrganizationDetail>(`/organizations/${seg(org)}`),

  connections: () => get<Connection[]>("/connections"),
  connection: (id: string) => get<Connection>(`/connections/${seg(id)}`),
  create: (input: ConnectionInput) => send<Connection>("post", "/connections", input),
  update: (id: string, input: { name?: string; description?: string; visibility?: string; version: number }) => send<Connection>("patch", `/connections/${seg(id)}`, input),
  remove: (id: string) => drop(`/connections/${seg(id)}`),
  tools: (id: string) => listed<Tool>(id, "tools/list", "tools"),
  resources: (id: string) => listed<{ uri: string; name?: string; title?: string; description?: string; mimeType?: string }>(id, "resources/list", "resources"),
  read: (id: string, uri: string) => rpc<Record<string, unknown>>(id, "resources/read", { uri }),
  call: (id: string, name: string, input: unknown) => rpc<Record<string, unknown>>(id, "tools/call", { name, arguments: input }),
  policies: (id: string) => get<Policy[]>(`/connections/${seg(id)}/policies`),
  setPolicy: (id: string, tool: string, enabled: boolean) => send<Policy>("put", `/connections/${seg(id)}/policies`, { tool, enabled, account: null }),

  account: (id: string) => get<ProviderAccount>(`/connections/${seg(id)}/account`),
  setAccount: (id: string, input: { kind: string; secret: string; label: string; header_name?: string }) => send<ProviderAccount>("post", `/connections/${seg(id)}/account`, input),
  authorize: (id: string, input: { client_id?: string; client_secret?: string }) => send<{ authorization_url: string }>("post", `/connections/${seg(id)}/account/authorize`, input),
  disconnect: (id: string) => drop(`/connections/${seg(id)}/account`),

  overview: () => get<ConnectionAccess[]>("/access"),
  grants: (id: string) => get<Grant[]>(`/connections/${seg(id)}/access`),
  grant: (id: string, input: { account: string; role: string; tools?: string[] }) => send<Grant>("post", `/connections/${seg(id)}/access`, input),
  revoke: (id: string, account: string) => drop(`/connections/${seg(id)}/access/${seg(account)}`),

  requestable: () => get<Requestable[]>("/requestable"),
  requests: () => get<PermissionRequest[]>("/requests"),
  request: (id: string) => get<PermissionRequest>(`/requests/${seg(id)}`),
  ask: (input: { connection: string; tools: string[]; reason: string }) => send<PermissionRequest>("post", "/requests", input),
  decide: (id: string, decisions: Record<string, boolean>, note: string) => send<PermissionRequest>("post", `/requests/${seg(id)}/decision`, { decisions, note }),
  cancelRequest: (id: string) => drop(`/requests/${seg(id)}`),

  directory: () => get<Entry[]>("/directory"),
  entry: (id: string) => get<Entry>(`/directory/${seg(id)}`),
  addEntry: (input: EntryInput) => send<Entry>("post", "/directory", input),
  saveEntry: (id: string, input: EntryInput, version: number) => send<Entry>("put", `/directory/${seg(id)}`, { input, version }),
  removeEntry: (id: string) => drop(`/directory/${seg(id)}`),
  entryGrants: (id: string) => get<Grant[]>(`/directory/${seg(id)}/access`),
  shareEntry: (id: string, account: string) => send<Grant>("post", `/directory/${seg(id)}/access`, { account }),
  unshareEntry: (id: string, account: string) => drop(`/directory/${seg(id)}/access/${seg(account)}`),
  release: (id: string, message: string) => send<Release>("post", `/directory/${seg(id)}/release`, { message }),
  withdraw: (id: string) => drop(`/directory/${seg(id)}/release`),
  reviews: () => get<Entry[]>("/reviews"),
  review: (id: string, input: { approve: boolean; version: number; note: string }) => send<Release>("post", `/directory/${seg(id)}/review`, input),

  hosts: () => get<Host[]>("/hosts"),
  removeHost: (id: string) => drop(`/hosts/${seg(id)}`),
  calls: () => get<Call[]>("/calls"),
  callDetail: (id: string) => get<Call>(`/calls/${seg(id)}`),
  cancelCall: (id: string) => send<Call>("post", `/calls/${seg(id)}/cancel`),
  assets: (id: string) => get<Asset[]>(`/calls/${seg(id)}/assets`),
  assetLink: async (id: string, index: number) => (await send<{ url: string }>("post", `/calls/${seg(id)}/assets/${index}/ticket`)).url,

  people: () => get<{ connected: boolean; items: AccountRef[] }>("/people"),
  resolve: (q: string) => get<AccountRef>("/people/resolve", { q }),
  useContacts: (enabled: boolean) => send<unknown>("put", "/contacts/connection", { enabled }),
  tings: () => get<{ subscribed: boolean; manage_url: string }>("/notifications/subscription"),
  setTings: (on: boolean) => (on ? send<unknown>("post", "/notifications/subscription") : drop("/notifications/subscription")),
  allowances: (silicon: string) => get<Allowance[]>("/allow", { silicon }),
  allow: (silicon: string, account: string) => send<Allowance>("post", "/allow", { silicon, account }),
  disallow: (silicon: string, account: string) => drop(`/allow/${seg(account)}`, { silicon }),
};

/** A connection's name from a service's: letters, digits, "-" and "_". */
export const connectionName = (name: string) =>
  name.normalize("NFKD").replace(/[\u0300-\u036f]/g, "").replace(/[^a-zA-Z0-9_-]+/g, "-").replace(/^-+|-+$/g, "").toLowerCase().slice(0, 80) || "mcp";


/** Who a sharing rule covers, in words. */
export function reach(connection: { visibility: string; owner: AccountRef }): string {
  if (connection.visibility === "circle") return "You and your Silicons";
  if (connection.visibility === "invited") return "Only who you add";
  const [kind, id = ""] = connection.visibility.split(":");
  const own = connection.owner.kind === kind ? connection.owner.display_name : "";
  return kind === "team" ? `Everyone in ${own || id.split("/")[1]}` : `Everyone at ${own || id}`;
}

/** The organizations and teams somebody may own connections for, as "organization:<id>" or "team:<org>/<id>". */
export const managedGroups = (work: WorkContext | undefined) =>
  (work?.share_targets ?? []).filter(target => {
    const org = work!.organizations.find(item => item.org_id === target.org_id);
    return org?.capabilities.admin || (target.type === "team" && org?.capabilities.team_admins.includes(target.id.split("/")[1] ?? ""));
  }).map(target => ({ value: `${target.type}:${target.id}`, name: target.name, type: target.type }));
