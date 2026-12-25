"use client";
/** One connection: its tools, who may use it, the provider account behind it, its resources and its settings. */
import { useParams, useRouter } from "next/navigation";
import { useEffect, useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ExternalLink } from "lucide-react";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { CodeBlock } from "@teamofsilicons/silicon-ui/code-block";
import { ConfirmMorph } from "@teamofsilicons/silicon-ui/confirm-morph";
import { CopyButton } from "@teamofsilicons/silicon-ui/copy-button";
import { Dialog, DialogContent } from "@teamofsilicons/silicon-ui/dialog";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import { Input } from "@teamofsilicons/silicon-ui/input";
import { SearchField } from "@teamofsilicons/silicon-ui/search-field";
import { Select } from "@teamofsilicons/silicon-ui/select";
import { Switch } from "@teamofsilicons/silicon-ui/switch";
import { Tabs, TabsList, TabsTrigger } from "@teamofsilicons/silicon-ui/tabs";
import { Textarea } from "@teamofsilicons/silicon-ui/textarea";
import { connect, reach, type Connection, type Grant, type Tool } from "@/lib/connect";
import { plural } from "@/lib/format";
import { notify } from "@/lib/notify";
import { StatusBadge } from "./connections";
import { PersonPicker } from "./people";
import { McpResult } from "./result";
import { ToolChecks } from "./requests";
import { Ago, Box, Failure, Loaded, Notice, Row, Screen, Section, Who, nameOf, styles, useChange } from "./ui";

const TABS = [["tools", "Tools"], ["access", "Access"], ["account", "Account"], ["resources", "Resources"], ["settings", "Settings"]] as const;
type Tab = (typeof TABS)[number][0];

export function ConnectionPage() {
  const { id, tab: [tab = "tools"] = [] } = useParams<{ id: string; tab?: string[] }>();
  const router = useRouter();
  const query = useQuery({ queryKey: ["connection", id], queryFn: () => connect.connection(id) });
  // Read here, not only on the Tools page: listing them is also what lets others ask for them by name.
  useTools(id, query.data?.status === "ready");
  return (
    <Screen title={query.data?.name ?? "Connection"} parent={{ label: "Connections", href: "/connections" }} actions={query.data && <StatusBadge status={query.data.status} />}>
      <Loaded query={query}>
        {connection => {
          const tabs = TABS.filter(([key]) => connection.can_manage || !["access", "settings"].includes(key)).filter(([key]) => key !== "account" || connection.auth_mode !== "none");
          const current = tabs.some(([key]) => key === tab) ? (tab as Tab) : "tools";
          return (
            <>
              <div className={styles.section}>
                {connection.description && <p className={styles.quiet}>{connection.description}</p>}
                <p className={styles.quiet}>Belongs to {nameOf(connection.owner)}{connection.can_manage ? `. Can be used by: ${reach(connection).toLowerCase()}${connection.visibility === "invited" ? "" : ", and who you add"}.` : "."}</p>
              </div>
              <Tabs value={current} onValueChange={value => router.push(`/connections/${connection.id}${value === "tools" ? "" : `/${value}`}`)}>
                <TabsList aria-label="Connection">{tabs.map(([key, label]) => <TabsTrigger key={key} value={key}>{label}</TabsTrigger>)}</TabsList>
              </Tabs>
              {current === "tools" && <Tools connection={connection} />}
              {current === "access" && <Access connection={connection} />}
              {current === "account" && <Account connection={connection} />}
              {current === "resources" && <Resources connection={connection} />}
              {current === "settings" && <SettingsTab key={connection.version} connection={connection} />}
            </>
          );
        }}
      </Loaded>
    </Screen>
  );
}

const useTools = (id: string, enabled = true) => useQuery({ queryKey: ["tools", id], queryFn: () => connect.tools(id), staleTime: Infinity, retry: false, enabled });

function Tools({ connection }: { connection: Connection }) {
  const query = useTools(connection.id, connection.status !== "authentication_required");
  const policies = useQuery({ queryKey: ["policies", connection.id], queryFn: () => connect.policies(connection.id), enabled: connection.can_manage });
  const [search, setSearch] = useState("");
  const [open, setOpen] = useState<Tool | null>(null);
  const turn = useChange(({ tool, on }: { tool: string; on: boolean }) => connect.setPolicy(connection.id, tool, on));
  if (connection.status === "authentication_required") {
    const mine = connection.auth_mode === "per-user" || connection.can_manage;
    return <EmptyState title="Sign in with the provider first" description={mine ? "Its tools show here once the provider account is connected." : `${nameOf(connection.owner)} has not connected the provider account yet.`} action={mine && <ButtonLink size="sm" href={`/connections/${connection.id}/account`}>Connect the account</ButtonLink>} />;
  }
  const off = new Set(policies.data?.filter(policy => !policy.account && !policy.enabled).map(policy => policy.tool));
  return (
    <Section
      title="Tools"
      text={connection.can_manage ? "Switch a tool off to stop everybody from using it, you included." : undefined}
      action={<div className={styles.actions}>
        {connection.allowed_tools && <ButtonLink size="sm" variant="secondary" href={`/requests/new?connection=${connection.id}`}>Ask for more</ButtonLink>}
        <Button size="sm" variant="secondary" loading={query.isFetching} onClick={() => void query.refetch()}>Refresh</Button>
      </div>}
    >
      <Loaded query={query}>
        {tools => {
          const found = tools.filter(tool => `${tool.name} ${tool.description ?? ""}`.toLowerCase().includes(search.trim().toLowerCase()));
          return tools.length === 0 ? <EmptyState title="No tools" description="This server answered, but it offers no tools." /> : (
            <>
              {tools.length > 8 && <SearchField label="Search tools" hideLabel placeholder={`Search ${plural(tools.length, "tool")}`} value={search} onValueChange={setSearch} />}
              <Box>
                {found.map(tool => {
                  const on = connection.can_manage ? !off.has(tool.name) : tool.enabled !== false;
                  return (
                    <Row
                      key={tool.name}
                      clamp
                      title={<><code>{tool.name}</code>{tool.annotations?.readOnlyHint ? <Badge size="sm">Reads only</Badge> : tool.annotations?.destructiveHint ? <Badge size="sm" tone="warning">Can delete</Badge> : null}</>}
                      note={tool.description}
                      end={<>
                        {tool.approved === false && <Badge size="sm" tone="warning">Not approved</Badge>}
                        {!connection.can_manage && tool.approved !== false && !on && <Badge size="sm">Switched off</Badge>}
                        <Button size="xs" variant="soft" onClick={() => setOpen(tool)}>{on && tool.approved !== false ? "Try it" : "Details"}</Button>
                        {connection.can_manage && <Switch aria-label={`Allow ${tool.name}`} checked={on} disabled={policies.isPending || (turn.isPending && turn.variables.tool === tool.name)} onCheckedChange={value => turn.mutate({ tool: tool.name, on: value })} />}
                      </>}
                    />
                  );
                })}
              </Box>
              {found.length === 0 && <p className={styles.quiet}>No tool matches “{search}”.</p>}
            </>
          );
        }}
      </Loaded>
      <Dialog open={open !== null} onOpenChange={value => !value && setOpen(null)}>
        {open && <DialogContent title={open.annotations?.title ?? open.title ?? open.name} description={open.description}><Runner key={open.name} connection={connection} tool={open} canRun={open.approved !== false && (connection.can_manage ? !off.has(open.name) : open.enabled !== false)} /></DialogContent>}
      </Dialog>
    </Section>
  );
}

/** The required inputs with a value of the right type, ready to change. */
function example(schema: Tool["inputSchema"]): string {
  const properties = (schema?.properties ?? {}) as Record<string, { type?: string; default?: unknown; examples?: unknown[]; enum?: unknown[] }>;
  const empty: Record<string, unknown> = { number: 0, integer: 0, boolean: false, array: [], object: {} };
  const required = (schema?.required ?? []) as string[];
  return JSON.stringify(Object.fromEntries(required.map(key => [key, properties[key]?.default ?? properties[key]?.examples?.[0] ?? properties[key]?.enum?.[0] ?? empty[properties[key]?.type ?? ""] ?? ""])), null, 2);
}

function Runner({ connection, tool, canRun }: { connection: Connection; tool: Tool; canRun: boolean }) {
  const [input, setInput] = useState(() => example(tool.inputSchema));
  const [wrong, setWrong] = useState("");
  const run = useChange((args: unknown) => connect.call(connection.id, tool.name, args), undefined, true);
  function submit(event: FormEvent) {
    event.preventDefault();
    try {
      const args: unknown = JSON.parse(input);
      if (typeof args !== "object" || args === null || Array.isArray(args)) throw new Error();
      setWrong("");
      run.mutate(args);
    } catch {
      setWrong('Write one JSON object, such as {"query": "release"}.');
    }
  }
  return (
    <div className={styles.form}>
      {canRun ? (
        <form className={styles.form} onSubmit={submit}>
          <Textarea label="Input (JSON)" rows={6} value={input} onChange={event => setInput(event.target.value)} error={wrong} spellCheck={false} style={{ fontFamily: "var(--font-mono)" }} />
          {tool.annotations?.readOnlyHint !== true && <p className={styles.quiet}>This runs for real and may change something at the provider.</p>}
          <div className={styles.actions}><Button type="submit" size="sm" loading={run.isPending}>Run</Button></div>
        </form>
      ) : <Notice title={tool.approved === false ? "You have no permission for this tool" : "This tool is switched off"} action={tool.approved === false && <ButtonLink size="sm" variant="secondary" href={`/requests/new?connection=${connection.id}&tool=${encodeURIComponent(tool.name)}`}>Ask for it</ButtonLink>} />}
      {run.error && <Failure error={run.error} />}
      {run.data && <McpResult result={run.data.result} callId={run.data.call_id} />}
      <details><summary className={styles.quiet}>What it accepts</summary><pre className={styles.pre} tabIndex={0}>{JSON.stringify(tool.inputSchema ?? {}, null, 2)}</pre></details>
    </div>
  );
}

function Access({ connection }: { connection: Connection }) {
  const grants = useQuery({ queryKey: ["grants", connection.id], queryFn: () => connect.grants(connection.id) });
  const [editing, setEditing] = useState<Grant | "new" | null>(null);
  const group = ["organization", "team"].includes(connection.owner.kind);
  const wide = group ? `${connection.owner.kind}:${connection.owner.id.replace(/^(organization|team):/, "")}` : "circle";
  const [name] = [group ? nameOf(connection.owner) : ""];
  const owns = connection.access === "owner" || connection.access === "custodian" || connection.access === "group_manager";
  const cover = useChange((visibility: string) => connect.update(connection.id, { visibility, version: connection.version }), "Saved");
  const revoke = useChange((grant: Grant) => connect.revoke(connection.id, grant.account.uuid), "Access removed");
  return (
    <>
      <Select
        label="Without asking"
        description="Everybody else needs to be added below, or asks and waits for an answer."
        value={connection.visibility}
        onValueChange={value => cover.mutate(value)}
        disabled={cover.isPending}
        options={[{ value: "invited", label: group ? "Only its admins" : "Only the owner" }, { value: wide, label: group ? `Everybody in ${name}` : "The owner and all of their Silicons" }]}
      />
      <Section title="Who you added" action={<Button size="sm" onClick={() => setEditing("new")}>Give access</Button>}>
        <Loaded query={grants}>
          {items => items.length === 0 ? <EmptyState title="Nobody yet" description="Add a Carbon, a Silicon, a team or an organization. You choose the tools." /> : (
            <Box>
              {items.map(grant => (
                <Row
                  key={grant.account.uuid}
                  title={<Who account={grant.account} />}
                  end={<>
                    {grant.role === "manage" ? <Badge tone="info">Manager</Badge> : <Badge>{grant.tools ? plural(grant.tools.length, "tool") : "All tools"}</Badge>}
                    {(owns || grant.role !== "manage") && <>
                      <Button size="xs" variant="soft" onClick={() => setEditing(grant)}>Change</Button>
                      <ConfirmMorph label="Remove" confirmLabel="Remove" prompt={`Remove ${nameOf(grant.account)}?`} onConfirm={() => revoke.mutateAsync(grant)} />
                    </>}
                  </>}
                />
              ))}
            </Box>
          )}
        </Loaded>
      </Section>
      <Dialog open={editing !== null} onOpenChange={value => !value && setEditing(null)}>
        {editing && <DialogContent title={editing === "new" ? "Give access" : `Change access of ${nameOf(editing.account)}`}><GrantForm connection={connection} grant={editing === "new" ? null : editing} managers={owns} done={() => setEditing(null)} /></DialogContent>}
      </Dialog>
    </>
  );
}

function GrantForm({ connection, grant, managers, done }: { connection: Connection; grant: Grant | null; managers: boolean; done: () => void }) {
  const tools = useTools(connection.id, connection.status === "ready");
  const [who, setWho] = useState(grant?.account.uuid ?? "");
  const [scope, setScope] = useState<string>(grant?.role === "manage" ? "manage" : grant?.tools ? "some" : "all");
  const [chosen, setChosen] = useState<string[]>(grant?.tools ?? []);
  const save = useChange(() => connect.grant(connection.id, { account: who, role: scope === "manage" ? "manage" : "use", ...(scope === "some" ? { tools: chosen } : {}) }), () => { notify.success("Access saved"); done(); }, true);
  const listed = tools.data ?? chosen.map(name => ({ name }) as Tool);
  return (
    <form className={styles.form} onSubmit={event => { event.preventDefault(); save.mutate(); }}>
      {!grant && <PersonPicker label="Who" value={who} onChange={setWho} groups />}
      <Select label="What they may do" value={scope} onValueChange={setScope} options={[
        { value: "all", label: "Use every tool" },
        { value: "some", label: "Use only some tools" },
        ...(managers ? [{ value: "manage", label: "Use and manage it" }] : []),
      ]} description={scope === "manage" ? "They can change the connection and who may use it. Only the owner can delete it." : undefined} />
      {scope === "some" && (tools.isLoading ? <p className={styles.quiet}>Loading its tools…</p> : listed.length > 0
        ? <ToolChecks tools={listed.map(tool => ({ name: tool.name, description: tool.description ?? "", read_only: tool.annotations?.readOnlyHint ?? null }))} value={chosen} onChange={setChosen} />
        : <Alert tone="warning" title="Its tools are not known yet">Connect the provider account and open Tools once, then choose here.</Alert>)}
      {save.error && <Failure error={save.error} />}
      <div className={styles.actions}><Button type="submit" size="sm" loading={save.isPending} disabled={!who || (scope === "some" && chosen.length === 0)}>Save</Button></div>
    </form>
  );
}

export const CALLBACK = "https://api.connect.teamofsilicons.com/oauth/callback";

function Account({ connection }: { connection: Connection }) {
  const client = useQueryClient();
  const query = useQuery({ queryKey: ["account", connection.id], queryFn: () => connect.account(connection.id) });
  const [own, setOwn] = useState(false);
  const [waiting, setWaiting] = useState(false);
  const [app, setApp] = useState({ client_id: "", client_secret: "" });
  const [credential, setCredential] = useState({ kind: "bearer", secret: "", label: "", header_name: "" });
  const [popup, setPopup] = useState<string | null>(null);
  const authorize = useChange((input: { client_id?: string; client_secret?: string }) => connect.authorize(connection.id, input), undefined, true);
  const save = useChange(() => connect.setAccount(connection.id, { kind: credential.kind, secret: credential.secret, label: credential.label, ...(credential.kind === "header" ? { header_name: credential.header_name } : {}) }), () => { setCredential({ ...credential, secret: "" }); notify.success("Account connected"); void client.invalidateQueries({ queryKey: ["tools", connection.id] }); }, true);
  const leave = useChange(() => connect.disconnect(connection.id), "Account disconnected");
  const mayChange = connection.auth_mode === "per-user" || connection.can_manage;

  // The provider answers in another window: look every few seconds whether the account is there.
  const { refetch } = query;
  useEffect(() => {
    if (!waiting) return;
    const timer = setInterval(async () => {
      const { data } = await refetch();
      if (!data?.connected) return;
      setWaiting(false);
      notify.success("Account connected");
      void client.invalidateQueries();
    }, 4_000);
    return () => clearInterval(timer);
  }, [waiting, refetch, client]);

  async function start(event?: FormEvent) {
    event?.preventDefault();
    // Opened before the request, while the press still allows it.
    const window_ = window.open("about:blank", "silicon-connect-provider", "popup,width=580,height=750");
    try {
      const { authorization_url } = await authorize.mutateAsync(own ? { client_id: app.client_id.trim(), ...(app.client_secret ? { client_secret: app.client_secret } : {}) } : {});
      if (window_) window_.location.href = authorization_url;
      setPopup(authorization_url);
      setWaiting(!query.data?.connected); // Signing in again: nothing here changes to wait for.
    } catch (error) {
      window_?.close();
      if ((error as { code?: string }).code === "registration_required") setOwn(true);
    }
  }
  return (
    <Loaded query={query}>
      {account => (
        <>
          <Box>
            <Row
              title={connection.auth_mode === "shared" ? "The account behind this connection" : "Your account with the provider"}
              note={connection.auth_mode === "shared" ? "Everybody you allow works through this one account, within the tools you allow." : "Only your own calls use it. Everybody else connects their own."}
              end={account.connected ? <Badge tone="success">{account.label ? `Connected: ${account.label}` : "Connected"}</Badge> : <Badge tone="warning">Not connected</Badge>}
            />
          </Box>
          {connection.host_id ? (
            <Section title="Connect it on that computer" text="This MCP runs on a computer of yours, so its keys stay there."><CodeBlock filename="Terminal" language="bash" code={`silicon-connect account connect ${connection.name}`} /></Section>
          ) : !mayChange ? <p className={styles.quiet}>{nameOf(connection.owner)} looks after this account.</p> : (
            <>
              <form className={styles.card} onSubmit={event => void start(event)}>
                <Section title={account.connected ? "Sign in again" : "Sign in with the provider"} text="A window opens at the provider. We keep the token encrypted, and no Silicon ever sees it." />
                {own && (
                  <>
                    <Notice title="Use an OAuth app of your own" action={<><code>{CALLBACK}</code><CopyButton value={CALLBACK} label="Copy the callback address" iconOnly variant="plain" /></>}>
                      Create one in the provider’s developer settings, with this callback address:
                    </Notice>
                    <div className={styles.formRow}>
                      <Input label="Client ID" value={app.client_id} onChange={event => setApp({ ...app, client_id: event.target.value })} required autoComplete="off" />
                      <Input label="Client secret" type="password" value={app.client_secret} onChange={event => setApp({ ...app, client_secret: event.target.value })} autoComplete="new-password" description="Leave it empty if the provider gave you none." />
                    </div>
                  </>
                )}
                {authorize.error && authorize.error.code !== "registration_required" && <Failure error={authorize.error} />}
                {waiting && <Alert title="Finish in the provider’s window">This page notices when you are done. {popup && <a href={popup} target="_blank" rel="noopener noreferrer">Open the window again</a>}</Alert>}
                <div className={styles.actions}>
                  <Button type="submit" size="sm" loading={authorize.isPending} variant={account.connected ? "secondary" : "primary"}>Sign in <ExternalLink size={14} aria-hidden /></Button>
                  {!own && <Button size="sm" variant="ghost" onClick={() => setOwn(true)}>Use an OAuth app of mine</Button>}
                  {account.connected && <ConfirmMorph label="Disconnect" confirmLabel="Disconnect" prompt="Disconnect the account?" onConfirm={() => leave.mutateAsync()} />}
                </div>
              </form>
              <details className={styles.section}>
                <summary className={styles.quiet}>Use an API key or token instead</summary>
                <form className={styles.card} onSubmit={event => { event.preventDefault(); save.mutate(); }}>
                  <div className={styles.formRow}>
                    <Select label="Kind" value={credential.kind} onValueChange={kind => setCredential({ ...credential, kind })} options={[{ value: "bearer", label: "Bearer token" }, { value: "header", label: "Custom header" }]} />
                    {credential.kind === "header" && <Input label="Header name" value={credential.header_name} onChange={event => setCredential({ ...credential, header_name: event.target.value })} required placeholder="X-API-Key" />}
                    <Input label="Name for this account" value={credential.label} onChange={event => setCredential({ ...credential, label: event.target.value })} placeholder="Work" />
                  </div>
                  <Input label="Secret" type="password" value={credential.secret} onChange={event => setCredential({ ...credential, secret: event.target.value })} required autoComplete="new-password" description="Stored encrypted. It is never shown again, not even to you." />
                  {save.error && <Failure error={save.error} />}
                  <div className={styles.actions}><Button type="submit" size="sm" loading={save.isPending}>Save</Button></div>
                </form>
              </details>
            </>
          )}
        </>
      )}
    </Loaded>
  );
}

function Resources({ connection }: { connection: Connection }) {
  const query = useQuery({ queryKey: ["tools", connection.id, "resources"], queryFn: () => connect.resources(connection.id), staleTime: Infinity, retry: false });
  const [open, setOpen] = useState<string | null>(null);
  const read = useChange((uri: string) => connect.read(connection.id, uri), undefined, true);
  return (
    <Section title="Resources" text="Files and data that the server offers to read.">
      <Loaded query={query}>
        {items => items.length === 0 ? <p className={styles.quiet}>This server offers none.</p> : (
          <Box>{items.map(item => <Row key={item.uri} clamp title={item.title ?? item.name ?? item.uri} note={item.description ?? item.uri} end={<Button size="xs" variant="soft" onClick={() => { setOpen(item.title ?? item.name ?? item.uri); read.mutate(item.uri); }}>Read</Button>} />)}</Box>
        )}
      </Loaded>
      <Dialog open={open !== null} onOpenChange={value => !value && setOpen(null)}>
        {open !== null && <DialogContent title={open}>{read.error ? <Failure error={read.error} /> : read.data ? <McpResult result={read.data.result} callId={read.data.call_id} /> : <p className={styles.quiet} role="status">Reading…</p>}</DialogContent>}
      </Dialog>
    </Section>
  );
}

function SettingsTab({ connection }: { connection: Connection }) {
  const router = useRouter();
  const [name, setName] = useState(connection.name);
  const [description, setDescription] = useState(connection.description);
  const save = useChange(() => connect.update(connection.id, { name: name.trim(), description: description.trim(), version: connection.version }), "Saved", true);
  const remove = useChange(() => connect.remove(connection.id), () => { notify.success(`${connection.name} deleted`); router.push("/connections"); });
  const owns = !["manager", "invited"].includes(connection.access);
  return (
    <>
      <form className={styles.form} onSubmit={event => { event.preventDefault(); save.mutate(); }}>
        <Input label="Name" value={name} onChange={event => setName(event.target.value)} required maxLength={80} pattern="[A-Za-z0-9_\-]+" title="Letters, digits, - and _" description="How Silicons call it. Commands that use the old name stop working." />
        <Textarea label="Description" rows={3} value={description} onChange={event => setDescription(event.target.value)} maxLength={1000} />
        {save.error && <Failure error={save.error} />}
        <div className={styles.actions}><Button type="submit" size="sm" loading={save.isPending}>Save</Button></div>
      </form>
      <Section title="Details">
        <dl className={styles.facts}>
          <div><dt>{connection.transport === "http" ? "Address" : "Command"}</dt><dd><code>{connection.url ?? [connection.command, ...connection.args].join(" ")}</code></dd></div>
          <div><dt>Account</dt><dd>{{ shared: "One for everybody", "per-user": "Everybody’s own", none: "Not needed" }[connection.auth_mode]}</dd></div>
          <div><dt>ID</dt><dd><code>{connection.id}</code></dd></div>
          <div><dt>Added</dt><dd><Ago at={connection.created_at} /></dd></div>
        </dl>
      </Section>
      {owns && <Section title="Delete" text="Everybody loses access at once, and the saved provider account is removed. This cannot be undone."><div className={styles.actions}><ConfirmMorph label="Delete connection" prompt={`Delete ${connection.name}?`} confirmMode="hold" onConfirm={() => remove.mutateAsync()} /></div></Section>}
    </>
  );
}
