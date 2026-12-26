"use client";
/** Admin: what people wait for, the providers' OAuth apps, and every service with its permissions. */
import { useParams, useRouter } from "next/navigation";
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { ConfirmMorph } from "@teamofsilicons/silicon-ui/confirm-morph";
import { CopyButton } from "@teamofsilicons/silicon-ui/copy-button";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import { Input } from "@teamofsilicons/silicon-ui/input";
import { SearchField } from "@teamofsilicons/silicon-ui/search-field";
import { Switch } from "@teamofsilicons/silicon-ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@teamofsilicons/silicon-ui/tabs";
import { Textarea } from "@teamofsilicons/silicon-ui/textarea";
import { ServiceTile } from "@/components/brand";
import { connect, type Admin, type AdminService, type Definition, type Permission, type ProviderApp } from "@/lib/connect";
import { plural, safeLink } from "@/lib/format";
import { notify } from "@/lib/notify";
import { Ago, Box, Failure, Loaded, Row, Screen, Section, Who, nameOf, styles, useChange } from "./ui";

const HOME = { label: "Admin", href: "/admin" };

export function AdminPage() {
  const { path: [tab = "requests", slug] = [] } = useParams<{ path?: string[] }>();
  const router = useRouter();
  const query = useQuery({ queryKey: ["admin"], queryFn: connect.admin });
  if (tab === "services" && slug) {
    const service = query.data?.services.find(item => item.slug === slug);
    return <Screen title={service?.name ?? "Add a service"} parent={HOME}><Loaded query={query}>{() => <Editor key={slug} service={service} />}</Loaded></Screen>;
  }
  return (
    <Screen title="Admin" actions={<ButtonLink size="sm" variant="secondary" href="/admin/services/new">Add a service</ButtonLink>}>
      <Loaded query={query}>
        {admin => (
          <>
            <dl className={styles.facts}>
              <div><dt>Waiting</dt><dd>{plural(admin.waiting, "request")}</dd></div>
              <div><dt>Ready services</dt><dd>{admin.services.filter(item => item.ready).length} of {admin.services.length}</dd></div>
              <div><dt>Connections</dt><dd>{admin.connections}, by {plural(admin.people, "owner")}</dd></div>
            </dl>
            <Tabs value={tab} onValueChange={value => router.push(value === "requests" ? "/admin" : `/admin/${value}`)}>
              <TabsList aria-label="Admin"><TabsTrigger value="requests">Requests</TabsTrigger><TabsTrigger value="keys">Keys</TabsTrigger><TabsTrigger value="services">Services</TabsTrigger></TabsList>
              <TabsContent value={tab} className={styles.panel}>{tab === "keys" ? <Keys admin={admin} /> : tab === "services" ? <All services={admin.services} /> : <Waiting services={admin.services} />}</TabsContent>
            </Tabs>
          </>
        )}
      </Loaded>
    </Screen>
  );
}

/** What still has to happen before people can connect it. */
function needs(service: AdminService): { text: string; href?: string } {
  if (!service.url) return { text: "Needs the address of its official MCP server", href: `/admin/services/${service.slug}` };
  if (service.url.includes("*")) return { text: "Each customer enters their own address and keys" };
  if (!service.has_app) return { text: `Needs an OAuth app at ${new URL(service.issuer!).host}`, href: "/admin/keys" };
  return { text: service.needs_app ? "Its OAuth app is saved" : "Needs no keys" };
}
const State = ({ service }: { service: AdminService }) =>
  service.ready ? <Badge tone="success">Ready</Badge> : !service.url ? <Badge>No address</Badge> : !service.has_app ? <Badge tone="warning">Keys needed</Badge> : <Badge>{service.url.includes("*") ? "Customers’ own keys" : "Not added"}</Badge>;

function Waiting({ services }: { services: AdminService[] }) {
  const items = services.filter(item => item.waiting > 0).sort((a, b) => b.waiting - a.waiting);
  return items.length === 0 ? <EmptyState title="Nobody waits" description="When people ask for a service that is not ready, it shows here with how many wait for it." />
    : items.map(item => <WaitingCard key={item.slug} service={item} />);
}
function WaitingCard({ service }: { service: AdminService }) {
  const [note, setNote] = useState("");
  const answer = useChange((add: boolean) => connect.answerService(service.slug, add, note.trim()), (_, add) => notify.success(`${service.name} ${add ? "added" : "declined"}. Everybody who waited gets a Ting.`), true);
  const need = needs(service);
  return (
    <article className={styles.card}>
      <div className={styles.head}><ServiceTile name={service.name} size="lg" /><div><h2 style={{ font: "var(--h3)" }}>{service.name}</h2><p className={styles.quiet}>{plural(service.waiting, "person", "people")} {service.waiting === 1 ? "waits" : "wait"}. {need.text}.</p></div></div>
      {service.note && <p className={styles.quiet}>{service.note}</p>}
      <details>
        <summary className={styles.quiet}>Who waits</summary>
        <Box>{service.waiting_for.map(item => <Row key={item.account.uuid} title={<Who account={item.account} />} note={item.note || undefined} end={<Ago at={item.created_at} />} />)}</Box>
      </details>
      <Input label="Note to them (optional)" value={note} onChange={event => setNote(event.target.value)} maxLength={1000} />
      {answer.error && <Failure error={answer.error} />}
      <div className={styles.actions}>
        <Button size="sm" loading={answer.isPending && answer.variables} disabled={answer.isPending || !service.url || !service.has_app} onClick={() => answer.mutate(true)}>Add</Button>
        {need.href && <ButtonLink size="sm" variant="secondary" href={need.href}>{service.url ? "Enter keys" : "Enter the address"}</ButtonLink>}
        <Button size="sm" variant="secondary" loading={answer.isPending && !answer.variables} disabled={answer.isPending} onClick={() => answer.mutate(false)}>Decline</Button>
        <ButtonLink size="sm" variant="ghost" href={`/admin/services/${service.slug}`}>Edit</ButtonLink>
      </div>
    </article>
  );
}

function Keys({ admin }: { admin: Admin }) {
  return (
    <>
      <Section title="OAuth apps" text="Some providers only accept apps that were registered with them. One app per provider is enough for all of its services.">
        <div className={styles.actions}><code className={styles.address}>{admin.callback_url}</code><CopyButton value={admin.callback_url} label="Copy the callback address" iconOnly variant="plain" /></div>
        <p className={styles.quiet}>Every app needs this callback address.</p>
      </Section>
      {[...admin.apps].sort((a, b) => Number(Boolean(a.client_id)) - Number(Boolean(b.client_id)) || b.services.length - a.services.length).map(app => <AppCard key={`${app.issuer}:${app.updated_at ?? 0}`} app={app} services={admin.services.filter(item => app.services.includes(item.name))} />)}
    </>
  );
}
function AppCard({ app, services }: { app: ProviderApp; services: AdminService[] }) {
  const [form, setForm] = useState({ client_id: app.client_id ?? "", client_secret: "" });
  const save = useChange(() => connect.saveApp({ issuer: app.issuer, client_id: form.client_id.trim(), ...(form.client_secret ? { client_secret: form.client_secret.trim() } : {}) }), "Saved", true);
  const remove = useChange(() => connect.removeApp(app.issuer), "Removed");
  const off = services.filter(item => item.url && item.has_app && !item.live);
  const add = useChange(async () => { for (const item of off) await connect.answerService(item.slug, true); }, "Added. Everybody who waited gets a Ting.");
  const page = safeLink(app.setup?.url);
  const waiting = services.reduce((sum, item) => sum + item.waiting, 0);
  return (
    <article className={styles.card} id={new URL(app.issuer).host}>
      <Section title={app.services.join(", ") || app.issuer} text={`${new URL(app.issuer).host}${waiting > 0 ? `. ${plural(waiting, "request")} waiting` : ""}`} action={app.client_id ? <Badge tone="success">Saved</Badge> : <Badge tone="warning">Keys needed</Badge>} />
      {app.setup && (
        <details open={!app.client_id}>
          <summary className={styles.quiet}>How to get them</summary>
          <ol className={styles.steps}>{app.setup.steps.map(step => <li key={step}>{step}</li>)}</ol>
          {page && <p><a href={page} target="_blank" rel="noopener noreferrer">Open {new URL(page).host}</a></p>}
        </details>
      )}
      <form className={styles.form} onSubmit={event => { event.preventDefault(); save.mutate(); }}>
        <div className={styles.formRow}>
          <Input label="Client ID" value={form.client_id} onChange={event => setForm({ ...form, client_id: event.target.value })} required autoComplete="off" />
          <Input label="Client secret" type="password" value={form.client_secret} onChange={event => setForm({ ...form, client_secret: event.target.value })} autoComplete="new-password" description={app.has_secret ? "One is saved. Leave this empty to keep it." : "Stored encrypted and never shown again."} />
        </div>
        {save.error && <Failure error={save.error} />}
        <div className={styles.actions}>
          <Button type="submit" size="sm" variant={off.length > 0 ? "secondary" : "primary"} loading={save.isPending}>Save</Button>
          {off.length > 0 && <Button size="sm" loading={add.isPending} onClick={() => add.mutate()}>{`Add ${off.length === 1 ? off[0]!.name : `all ${off.length} services`}`}</Button>}
          {app.client_id && <ConfirmMorph label="Remove" confirmLabel="Remove" prompt="Nobody can sign in through it any more." onConfirm={() => remove.mutateAsync()} />}
        </div>
      </form>
      {app.updated_by && <p className={styles.quiet}>Saved by {nameOf(app.updated_by)}, <Ago at={app.updated_at} />.</p>}
    </article>
  );
}

function All({ services }: { services: AdminService[] }) {
  const [search, setSearch] = useState("");
  const found = services.filter(item => `${item.name} ${item.category}`.toLowerCase().includes(search.trim().toLowerCase()));
  return (
    <>
      <SearchField label="Search services" hideLabel placeholder={`Search ${plural(services.length, "service")}`} value={search} onValueChange={setSearch} />
      <Box>
        {found.map(item => (
          <Row key={item.slug} href={`/admin/services/${item.slug}`} lead={<ServiceTile name={item.name} />} title={item.name}
            note={[item.permissions.map(permission => permission.name).join(", ") || "No permissions yet", item.connections > 0 && `${item.connections} connected`, item.waiting > 0 && `${item.waiting} waiting`].filter(Boolean).join(" · ")}
            end={<State service={item} />} />
        ))}
      </Box>
    </>
  );
}

const BLANK: Definition = { slug: "", name: "", description: "", category: "Other", source_url: null, url: null, auth: "oauth", needs_app: false, issuer: null, setup: null, permissions: [], ungrouped: [], scopes: [], note: "" };
const slugOf = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40);
const split = (text: string) => [...new Set(text.split(/[\s,]+/).filter(Boolean))];

/** One service: its address, how it signs in, and which tools each permission covers. */
function Editor({ service }: { service?: AdminService }) {
  const router = useRouter();
  const [form, setForm] = useState<Definition>(() => Object.fromEntries(Object.keys(BLANK).map(key => [key, (service ?? BLANK)[key as keyof Definition]])) as unknown as Definition);
  const set = (change: Partial<Definition>) => setForm({ ...form, ...change });
  const setPermission = (index: number, change: Partial<Permission>) => set({ permissions: form.permissions.map((item, at) => (at === index ? { ...item, ...change } : item)) });
  const save = useChange(() => connect.saveService({ ...form, slug: service?.slug ?? slugOf(form.name), url: form.url?.trim() || null, source_url: form.source_url?.trim() || null, issuer: form.issuer?.trim() || null }), saved => { notify.success("Saved"); if (!service) router.push(`/admin/services/${saved.slug}`); }, true);
  const live = useChange((add: boolean) => connect.answerService(service!.slug, add), "Saved");
  const grouped = new Set(form.permissions.flatMap(item => item.tools));
  const loose = [...new Set([...form.ungrouped, ...(service?.seen_tools ?? [])])].filter(tool => !grouped.has(tool));
  return (
    <>
      {service && (
        <Box>
          <Row title="Everybody can connect it" note={needs(service).text} end={<><State service={service} /><Switch aria-label="Everybody can connect it" checked={service.live} disabled={live.isPending || (!service.live && (!service.url || !service.has_app))} onCheckedChange={on => live.mutate(on)} /></>} />
        </Box>
      )}
      <form className={styles.form} onSubmit={event => { event.preventDefault(); save.mutate(); }}>
        <div className={styles.formRow}>
          <Input label="Name" value={form.name} onChange={event => set({ name: event.target.value })} required maxLength={60} />
          <Input label="Category" value={form.category} onChange={event => set({ category: event.target.value })} required maxLength={40} />
        </div>
        <Input label="What it is" value={form.description} onChange={event => set({ description: event.target.value })} maxLength={300} />
        <div className={styles.formRow}>
          <Input label="Address of its MCP server" type="url" value={form.url ?? ""} onChange={event => set({ url: event.target.value })} placeholder="https://mcp.example.com/mcp" description="Only the provider’s official server: people sign in to it." />
          <Input label="Its documentation" type="url" value={form.source_url ?? ""} onChange={event => set({ source_url: event.target.value })} />
        </div>
        <Box>
          <Row title="People sign in" note="Off: the server is open to everybody." end={<Switch aria-label="People sign in" checked={form.auth === "oauth"} onCheckedChange={on => set({ auth: on ? "oauth" : "none", needs_app: on && form.needs_app })} />} />
          <Row title="It needs an OAuth app of ours" note="Off: we register automatically." end={<Switch aria-label="It needs an OAuth app of ours" checked={form.needs_app} disabled={form.auth !== "oauth"} onCheckedChange={needs_app => set({ needs_app })} />} />
        </Box>
        {form.needs_app && <Input label="Issuer" type="url" value={form.issuer ?? ""} onChange={event => set({ issuer: event.target.value })} required placeholder="https://accounts.google.com" description="Who signs people in. Services with the same issuer share one OAuth app." />}

        <Section title="Permissions" text="What people switch on and off. A tool may be in several." action={<Button size="sm" variant="secondary" onClick={() => set({ permissions: [...form.permissions, { id: "", name: "", description: "", tools: [], scopes: [] }] })}>Add a permission</Button>}>
          {service && service.connections > 0 && <Alert title="Changes reach everybody at once">Whoever already has a permission gets the tools that it covers from now on.</Alert>}
          {form.permissions.map((item, index) => (
            <div key={index} className={styles.card}>
              <div className={styles.formRow}>
                <Input label="Name" value={item.name} onChange={event => setPermission(index, { name: event.target.value, id: service?.permissions.some(old => old.id === item.id) ? item.id : slugOf(event.target.value) })} required maxLength={40} placeholder="Read" />
                <Input label="In plain words" value={item.description} onChange={event => setPermission(index, { description: event.target.value })} maxLength={200} placeholder="Search and read mail" />
              </div>
              <Lines label="Tools" value={item.tools} onChange={tools => setPermission(index, { tools })} description="One per line." />
              <details>
                <summary className={styles.quiet}>Access it needs at the provider{item.scopes.length > 0 ? ` (${item.scopes.length})` : ""}</summary>
                <Lines label="OAuth scopes" value={item.scopes} onChange={scopes => setPermission(index, { scopes })} description="One per line. Everybody is asked for the scopes of all permissions when they sign in. Leave all of them empty to ask for what the server suggests." />
              </details>
              <div className={styles.actions}><Button size="xs" variant="ghost" onClick={() => set({ permissions: form.permissions.filter((_, at) => at !== index) })}>Remove this permission</Button></div>
            </div>
          ))}
          <Lines label="Tools in no permission" value={form.ungrouped} onChange={ungrouped => set({ ungrouped })} description="They are offered together as “Everything else”." />
          {loose.length > 0 && <p className={styles.quiet}>Not in any permission: {loose.join(", ")}.</p>}
          {service?.url && service.seen_tools.length === 0 && <p className={styles.quiet}>To see its real tools here, <a href={`/services/${service.slug}`}>connect it yourself</a> and open its page once.</p>}
        </Section>
        <Textarea label="Notes for admins" rows={3} value={form.note} onChange={event => set({ note: event.target.value })} maxLength={2000} />
        {save.error && <Failure error={save.error} />}
        <div className={styles.actions}><Button type="submit" loading={save.isPending}>{service ? "Save" : "Add"}</Button></div>
      </form>
    </>
  );
}

/** A list as text, split again when the field is left so that typing is never interrupted. */
function Lines({ label, description, value, onChange }: { label: string; description?: string; value: string[]; onChange: (items: string[]) => void }) {
  const [text, setText] = useState(value.join("\n"));
  return <Textarea label={label} rows={Math.min(8, Math.max(2, value.length))} value={text} onChange={event => { setText(event.target.value); onChange(split(event.target.value)); }} description={description} spellCheck={false} style={{ fontFamily: "var(--font-mono)" }} />;
}
