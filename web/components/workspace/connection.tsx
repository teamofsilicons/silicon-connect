"use client";
/** One connection: who can use it and for what. Its account, single tools, resources and details are under Advanced. */
import { useParams, useRouter } from "next/navigation";
import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { CodeBlock } from "@teamofsilicons/silicon-ui/code-block";
import { ConfirmMorph } from "@teamofsilicons/silicon-ui/confirm-morph";
import { Dialog, DialogContent } from "@teamofsilicons/silicon-ui/dialog";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import { Input } from "@teamofsilicons/silicon-ui/input";
import { SearchField } from "@teamofsilicons/silicon-ui/search-field";
import SegmentedControl from "@teamofsilicons/silicon-ui/segmented-control";
import { Select } from "@teamofsilicons/silicon-ui/select";
import { Switch } from "@teamofsilicons/silicon-ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@teamofsilicons/silicon-ui/tabs";
import { Textarea } from "@teamofsilicons/silicon-ui/textarea";
import { allowedWords, canSignIn, connect, reach, signInWorks, titleOf, type Connection, type Grant, type Tool } from "@/lib/connect";
import { plural } from "@/lib/format";
import { notify } from "@/lib/notify";
import { StatusBadge } from "./connections";
import { PersonPicker } from "./people";
import { McpResult } from "./result";
import { ToolChecks } from "./requests";
import { OwnApp, PermissionSwitches, signInAgain, useSignIn } from "./services";
import { Ago, Box, Failure, Loaded, Notice, Row, Screen, Section, Who, nameOf, styles, useChange } from "./ui";

const MORE = [["account", "Account"], ["tools", "Tools"], ["resources", "Resources"], ["settings", "Details"]] as const;
type Tab = "access" | (typeof MORE)[number][0];

export function ConnectionPage() {
  const { id, tab: [tab = ""] = [] } = useParams<{ id: string; tab?: string[] }>();
  const router = useRouter();
  const query = useQuery({ queryKey: ["connection", id], queryFn: () => connect.connection(id) });
  // Read here, not only on the Tools page: listing them is also what lets others ask for them by name.
  useTools(id, query.data?.status === "ready");
  return (
    <Screen title={query.data ? titleOf(query.data) : "Connection"} parent={{ label: "Services", href: "/connections" }} actions={query.data && <StatusBadge status={query.data.status} />}>
      <Loaded query={query}>
        {connection => {
          const manages = connection.can_manage;
          const signsIn = canSignIn(connection);
          const more = MORE.filter(([key]) => key === "account" ? signsIn : key !== "settings" || manages);
          const current: Tab = more.find(([key]) => key === tab)?.[0] ?? (manages ? "access" : "tools");
          const go = (value: string) => router.push(`/connections/${connection.id}${value === "access" ? "" : `/${value}`}`);
          const content = (
            <>
              {current !== "access" && <div className={styles.actions}><SegmentedControl label={manages ? "Advanced" : "Show"} value={current} onValueChange={go} options={more.map(([value, label]) => ({ value, label }))} /></div>}
              {!manages && <p className={styles.quiet}>Belongs to {nameOf(connection.owner)}. You may use: {allowedWords(connection.allowed_tools).toLowerCase()}.</p>}
              {current === "tools" && <Tools connection={connection} />}
              {current === "access" && <Access connection={connection} />}
              {current === "account" && <Account connection={connection} />}
              {current === "resources" && <Resources connection={connection} />}
              {current === "settings" && <SettingsTab key={connection.version} connection={connection} />}
            </>
          );
          const main = current === "access" ? "access" : "advanced";
          return (
            <>
              {connection.status === "authentication_required" && current !== "account" && <Finish connection={connection} signsIn={signsIn} />}
              {!manages ? content : (
                <Tabs value={main} onValueChange={value => go(value === "access" ? "access" : more[0]![0])}>
                  <TabsList aria-label="Connection"><TabsTrigger value="access">Who can use it</TabsTrigger><TabsTrigger value="advanced">Advanced</TabsTrigger></TabsList>
                  <TabsContent value={main} className={styles.panel}>{content}</TabsContent>
                </Tabs>
              )}
            </>
          );
        }}
      </Loaded>
    </Screen>
  );
}

/** Not signed in with the provider yet, or not any more. */
function Finish({ connection, signsIn }: { connection: Connection; signsIn: boolean }) {
  const signIn = useSignIn();
  const again = connection.account?.sign_in_again;
  const title = signsIn ? (again ? `Sign in to ${titleOf(connection)} again` : `Sign in to finish connecting ${titleOf(connection)}`) : `${nameOf(connection.owner)} has to sign in ${again ? "again" : "first"}`;
  return (
    <>
      <Notice tone="warning" title={title} action={signsIn && !connection.host_id && <Button size="sm" loading={signIn.busy !== null} onClick={() => signIn.run("finish", signInAgain(connection))}>{again ? "Sign in again" : "Sign in"}</Button>}>
        {again && "Its sign-in stopped working. "}{signsIn ? "Nothing works until you do." : "It works again as soon as they do."}
      </Notice>
      {signIn.note}
      {signIn.error && <Failure error={signIn.error} />}
    </>
  );
}

const useTools = (id: string, enabled = true) => useQuery({ queryKey: ["tools", id], queryFn: () => connect.tools(id), staleTime: Infinity, retry: false, enabled });

function Tools({ connection }: { connection: Connection }) {
  const query = useTools(connection.id, connection.status !== "authentication_required");
  const policies = useQuery({ queryKey: ["policies", connection.id], queryFn: () => connect.policies(connection.id), enabled: connection.can_manage });
  const [search, setSearch] = useState("");
  const [open, setOpen] = useState<Tool | null>(null);
  const turn = useChange(({ tool, on }: { tool: string; on: boolean }) => connect.setPolicy(connection.id, tool, on));
  if (connection.status === "authentication_required") return <EmptyState title="No tools to show yet" description="They show here after the sign-in." />;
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
  // The message ends with the address of the question's page.
  const question = run.error?.code === "confirmation_required" ? /\/confirmations\/\S+$/.exec(run.error.message)?.[0] : undefined;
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
      {question ? <Notice title="The service wants a confirmation first" action={<ButtonLink size="sm" href={question}>Open the question</ButtonLink>}>Nothing has happened yet. Whoever the provider account belongs to answers it.</Notice> : run.error && <Failure error={run.error} />}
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
      <Section title="Who can use it" text={connection.visibility === "invited" ? "Only you and who is listed here. Silicons ask you for access, and you allow it or not." : `${reach(connection)}, and who is listed here.`} action={<Button size="sm" onClick={() => setEditing("new")}>Give access</Button>}>
        <Loaded query={grants}>
          {items => items.length === 0 ? <EmptyState title="Nobody yet" description="When a Silicon asks to use it, you get a Ting and answer with one press. You can also give access yourself." /> : (
            <Box>
              {items.map(grant => (
                <Row
                  key={grant.account.uuid}
                  title={<Who account={grant.account} />}
                  end={<>
                    {grant.role === "manage" ? <Badge tone="info">Manager</Badge> : <Badge>{allowedWords(grant.tools, connection.permissions)}</Badge>}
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
      <Select
        label="Without asking"
        description="Everybody else asks you first, or you add them above."
        value={connection.visibility}
        onValueChange={value => cover.mutate(value)}
        disabled={cover.isPending}
        options={[{ value: "invited", label: group ? "Only its admins" : "Only you" }, { value: wide, label: group ? `Everybody in ${name}` : "You and all of your Silicons" }]}
      />
      <Dialog open={editing !== null} onOpenChange={value => !value && setEditing(null)}>
        {editing && <DialogContent title={editing === "new" ? "Give access" : `Change access of ${nameOf(editing.account)}`}><GrantForm connection={connection} grant={editing === "new" ? null : editing} managers={owns} done={() => setEditing(null)} /></DialogContent>}
      </Dialog>
    </>
  );
}

function GrantForm({ connection, grant, managers, done }: { connection: Connection; grant: Grant | null; managers: boolean; done: () => void }) {
  const tools = useTools(connection.id, connection.status === "ready");
  const groups = connection.permissions;
  const fits = groups.length > 0 && grant?.role !== "manage" && (grant?.tools ?? []).every(tool => tool.startsWith("group:"));
  const [simple, setSimple] = useState(fits);
  const [on, setOn] = useState(grant?.tools && fits ? grant.tools.map(tool => tool.slice(6)) : groups.map(item => item.id));
  const [who, setWho] = useState(grant?.account.uuid ?? "");
  const [scope, setScope] = useState<string>(grant?.role === "manage" ? "manage" : grant?.tools ? "some" : "all");
  const [chosen, setChosen] = useState<string[]>((grant?.tools ?? []).filter(tool => !tool.startsWith("group:")));
  const save = useChange(() => {
    if (simple) return connect.grant(connection.id, { account: who, role: "use", ...(groups.every(item => on.includes(item.id)) ? {} : { tools: on.map(id => `group:${id}`) }) });
    return connect.grant(connection.id, { account: who, role: scope === "manage" ? "manage" : "use", ...(scope === "some" ? { tools: chosen } : {}) });
  }, () => { notify.success("Access saved"); done(); }, true);
  const listed = tools.data ?? chosen.map(name => ({ name }) as Tool);
  const nothing = simple ? on.length === 0 : scope === "some" && chosen.length === 0;
  return (
    <form className={styles.form} onSubmit={event => { event.preventDefault(); save.mutate(); }}>
      {!grant && <PersonPicker label="Who" value={who} onChange={setWho} groups />}
      {simple ? <PermissionSwitches items={groups} value={on} onChange={setOn} /> : (
        <>
          <Select label="What they may do" value={scope} onValueChange={setScope} options={[
            { value: "all", label: "Use every tool" },
            { value: "some", label: "Use only some tools" },
            ...(managers ? [{ value: "manage", label: "Use and manage it" }] : []),
          ]} description={scope === "manage" ? "They can change the connection and who may use it. Only the owner can delete it." : undefined} />
          {scope === "some" && (tools.isLoading ? <p className={styles.quiet}>Loading its tools…</p> : listed.length > 0
            ? <ToolChecks tools={listed.map(tool => ({ name: tool.name, description: tool.description ?? "", read_only: tool.annotations?.readOnlyHint ?? null }))} value={chosen} onChange={setChosen} />
            : <Alert tone="warning" title="Its tools are not known yet">Sign in with the provider first, then choose here.</Alert>)}
        </>
      )}
      {save.error && <Failure error={save.error} />}
      <div className={styles.actions}>
        <Button type="submit" size="sm" loading={save.isPending} disabled={!who || nothing}>{grant ? "Save" : "Give access"}</Button>
        {groups.length > 0 && <Button size="sm" variant="ghost" onClick={() => setSimple(!simple)}>{simple ? "Advanced" : "Back to simple"}</Button>}
      </div>
    </form>
  );
}

function Account({ connection }: { connection: Connection }) {
  const client = useQueryClient();
  const query = useQuery({ queryKey: ["account", connection.id], queryFn: () => connect.account(connection.id) });
  const signIn = useSignIn();
  const [credential, setCredential] = useState({ kind: "bearer", secret: "", label: "", header_name: "" });
  const save = useChange(() => connect.setAccount(connection.id, { kind: credential.kind, secret: credential.secret, label: credential.label, ...(credential.kind === "header" ? { header_name: credential.header_name } : {}) }), () => { setCredential({ ...credential, secret: "" }); notify.success("Account connected"); void client.invalidateQueries({ queryKey: ["tools", connection.id] }); }, true);
  const leave = useChange(() => connect.disconnect(connection.id), "Account disconnected");
  return (
    <Loaded query={query}>
      {account => (
        <>
          <Box>
            <Row
              title={connection.auth_mode === "shared" ? "The account behind this connection" : "Your account with the provider"}
              note={`${connection.auth_mode === "shared" ? "Everybody you allow works through this one account, within what you allow." : "Only your own calls use it. Everybody else connects their own."}${account.own_app ? " It signs in with your own OAuth app." : ""}${account.sign_in_again ? " Its sign-in stopped working." : ""}${account.connected && !connection.host_id ? " Disconnecting it erases the answers of its calls." : ""}`}
              end={signInWorks(account) ? <Badge tone="success">{account.label ? `Connected: ${account.label}` : "Connected"}</Badge> : <Badge tone="warning">{account.connected ? "Sign-in needed" : "Not connected"}</Badge>}
            />
          </Box>
          {connection.host_id ? (
            <Section title="Connect it on that computer" text="This MCP runs on a computer of yours, so its keys stay there."><CodeBlock filename="Terminal" language="bash" code={`silicon-connect account connect ${connection.name}`} /></Section>
          ) : (
            <>
              {signIn.note}
              {signIn.error && <Failure error={signIn.error} />}
              <div className={styles.actions}>
                <Button size="sm" variant={signInWorks(account) ? "secondary" : "primary"} loading={signIn.busy === "again"} onClick={() => signIn.run("again", signInAgain(connection))}>{account.connected ? "Sign in again" : "Sign in"}</Button>
                {account.own_app && <Button size="sm" variant="ghost" loading={signIn.busy === "default"} onClick={() => signIn.run("default", signInAgain(connection, { default_app: true }))}>Use Silicon Connect’s app again</Button>}
                {account.connected && <ConfirmMorph label="Disconnect" confirmLabel="Disconnect" prompt="Disconnect the account?" onConfirm={() => leave.mutateAsync()} />}
              </div>
              <Section title={account.own_app ? "Change your OAuth app" : "Use an OAuth app of your own"} text="For developers and companies that want their own name, limits and approval at the provider."><OwnApp service={connection.service} permissions={connection.permissions} busy={signIn.busy === "own"} onSubmit={app => signIn.run("own", signInAgain(connection, app))} /></Section>
              <Section title="Use an API key or token instead">
                <form className={styles.form} onSubmit={event => { event.preventDefault(); save.mutate(); }}>
                  <div className={styles.formRow}>
                    <Select label="Kind" value={credential.kind} onValueChange={kind => setCredential({ ...credential, kind })} options={[{ value: "bearer", label: "Bearer token" }, { value: "header", label: "Custom header" }]} />
                    {credential.kind === "header" && <Input label="Header name" value={credential.header_name} onChange={event => setCredential({ ...credential, header_name: event.target.value })} required placeholder="X-API-Key" />}
                    <Input label="Name for this account" value={credential.label} onChange={event => setCredential({ ...credential, label: event.target.value })} placeholder="Work" />
                  </div>
                  <Input label="Secret" type="password" value={credential.secret} onChange={event => setCredential({ ...credential, secret: event.target.value })} required autoComplete="new-password" description="Stored encrypted. It is never shown again, not even to you." />
                  {save.error && <Failure error={save.error} />}
                  <div className={styles.actions}><Button type="submit" size="sm" variant="secondary" loading={save.isPending}>Save</Button></div>
                </form>
              </Section>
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
      {owns && <Section title="Delete" text="Everybody loses access at once. The saved provider account and the answers of all calls are erased. This cannot be undone."><div className={styles.actions}><ConfirmMorph label="Delete connection" prompt={`Delete ${connection.name}?`} confirmMode="hold" onConfirm={() => remove.mutateAsync()} /></div></Section>}
    </>
  );
}
