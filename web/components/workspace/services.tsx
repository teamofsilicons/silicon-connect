"use client";
/** Services: what you connected, everything you can connect in one press, and asking for what is not ready yet. */
import { useParams, useRouter, useSearchParams } from "next/navigation";
import { useDeferredValue, useEffect, useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { CopyButton } from "@teamofsilicons/silicon-ui/copy-button";
import { Input } from "@teamofsilicons/silicon-ui/input";
import { SiliconLink } from "@teamofsilicons/silicon-ui/provider";
import { SearchField } from "@teamofsilicons/silicon-ui/search-field";
import { Switch } from "@teamofsilicons/silicon-ui/switch";
import { ServiceTile } from "@/components/brand";
import { canSignIn, connect, managedGroups, signInWorks, titleOf, type Connection, type Permission, type Service } from "@/lib/connect";
import { plural } from "@/lib/format";
import { notify } from "@/lib/notify";
import { slackAppLink } from "@/lib/slack";
import { StatusBadge } from "./connections";
import { Box, ConnectionTile, Failure, Loaded, Notice, Row, Screen, Section, nameOf, styles, useChange } from "./ui";

interface SignIn { id: string; url: string | null; connected?: boolean }
/**
 * Connects in one press: the provider's window opens, and this page notices when it is done. `busy` is what was
 * pressed, for pages with many buttons.
 */
export function useSignIn(done?: (connection: string) => void) {
  const client = useQueryClient();
  const [open, setOpen] = useState<SignIn | null>(null);
  const start = useChange(({ begin }: { key: string; begin: () => Promise<SignIn>; popup: Window | null }) => begin(), (result, { popup }) => {
    if (result.url && popup) popup.location.href = result.url;
    else popup?.close();
    if (result.url) setOpen(result);
    else { notify.success("Connected"); done?.(result.id); }
  }, true);
  const watch = open && !open.connected ? open.id : null;
  useEffect(() => {
    if (!watch) return;
    const timer = setInterval(async () => {
      const account = await connect.account(watch).catch(() => null);
      if (!signInWorks(account)) return;
      clearInterval(timer);
      setOpen(null);
      notify.success("Connected");
      void client.invalidateQueries();
      done?.(watch);
    }, 3_000);
    return () => clearInterval(timer);
  }, [watch, client, done]);
  return {
    busy: start.isPending ? start.variables.key : null,
    error: start.error,
    /** `quiet`: nothing to sign in to, so no window. */
    run(key: string, begin: () => Promise<SignIn>, quiet = false) {
      // Opened before the request, while the press still allows it.
      const popup = quiet ? null : window.open("about:blank", "silicon-connect-provider", "popup,width=580,height=750");
      start.mutate({ key, begin, popup }, { onError: () => popup?.close() });
    },
    note: open?.url ? (
      <Alert title="Finish in the provider’s window">This page notices when you are done. <a href={open.url} target="_blank" rel="noopener noreferrer">Open the window again</a></Alert>
    ) : null,
  };
}
export const connectService = (slug: string, input: Parameters<typeof connect.connectService>[1] = {}) => async (): Promise<SignIn> => {
  const { connection, authorization_url } = await connect.connectService(slug, input);
  return { id: connection.id, url: authorization_url, connected: signInWorks(connection.account) };
};
export const signInAgain = (connection: Connection, input: Parameters<typeof connect.authorize>[1] = {}) => async (): Promise<SignIn> => ({
  id: connection.id, url: (await connect.authorize(connection.id, input)).authorization_url, connected: signInWorks(connection.account),
});

/** Permissions in plain words, each with a switch. */
export function PermissionSwitches({ items, value, onChange }: { items: Pick<Permission, "id" | "name" | "description">[]; value: string[]; onChange: (ids: string[]) => void }) {
  return (
    <Box>
      {items.map(item => (
        <Row key={item.id} title={item.name} note={item.description} end={<Switch aria-label={item.name} checked={value.includes(item.id)} onCheckedChange={on => onChange(on ? [...value, item.id] : value.filter(id => id !== item.id))} />} />
      ))}
    </Box>
  );
}

function ConnectionRow({ item, signIn }: { item: Connection; signIn: ReturnType<typeof useSignIn> }) {
  const page = `/connections/${item.id}`;
  const lead = <ConnectionTile name={item.name} />;
  if (item.account?.sign_in_again && canSignIn(item)) return (
    <Row
      lead={lead}
      title={<SiliconLink href={page}>{titleOf(item)}</SiliconLink>}
      note="Its sign-in stopped working"
      end={<Button size="sm" variant="secondary" aria-label={`Sign in again: ${titleOf(item)}`} loading={signIn.busy === item.id} disabled={signIn.busy !== null} onClick={() => signIn.run(item.id, signInAgain(item))}>Sign in again</Button>}
    />
  );
  return (
    <Row
      href={page}
      lead={lead}
      title={titleOf(item)}
      note={item.account?.sign_in_again ? `${nameOf(item.owner)} has to sign in again` : item.can_manage ? (item.account?.label && item.account.connected ? item.account.label : undefined) : item.allowed_tools ? `You may use ${plural(item.allowed_tools.length, "tool")}` : "You may use everything"}
      end={<StatusBadge status={item.status} />}
    />
  );
}

export function Services() {
  const owner = useSearchParams().get("owner") ?? undefined;
  const services = useQuery({ queryKey: ["services"], queryFn: connect.services });
  const connections = useQuery({ queryKey: ["connections"], queryFn: connect.connections });
  const requests = useQuery({ queryKey: ["requests"], queryFn: connect.requests });
  const work = useQuery({ queryKey: ["work"], queryFn: connect.work, enabled: owner !== undefined });
  const group = managedGroups(work.data).find(item => item.value === owner);
  const signIn = useSignIn();
  const waiting = requests.data?.filter(request => request.can_decide && request.status === "pending") ?? [];
  const groups = new Map<string, Connection[]>();
  for (const item of connections.data ?? []) {
    const title = item.access === "owner" ? "Connected" : ["organization", "team"].includes(item.owner.kind) ? nameOf(item.owner) : item.access === "custodian" ? "Your Silicons’" : "Shared with you";
    groups.set(title, [...(groups.get(title) ?? []), item]);
  }
  const order = ["Your Silicons’", "Connected"];
  return (
    <Screen title={group ? `Services for ${group.name}` : "Services"}>
      {waiting.length > 0 && (
        <Notice
          title={waiting.length === 1 ? `${nameOf(waiting[0]!.requester)} asks to use your ${waiting[0]!.connection_name}` : `${waiting.length} requests wait for your answer`}
          action={<ButtonLink size="sm" href={waiting.length === 1 ? `/requests/${waiting[0]!.id}` : "/requests"}>{waiting.length === 1 ? "Answer it" : "See them"}</ButtonLink>}
        >
          {waiting.length === 1 && waiting[0]!.reason}
        </Notice>
      )}
      {signIn.note}
      {signIn.error && <Failure error={signIn.error} />}
      {!owner && [...groups].sort(([a], [b]) => (order.indexOf(b) - order.indexOf(a)) || a.localeCompare(b)).map(([title, list]) => (
        <Section key={title} title={title}><Box>{list.map(item => <ConnectionRow key={item.id} item={item} signIn={signIn} />)}</Box></Section>
      ))}
      {connections.error && <Failure error={connections.error} retry={() => void connections.refetch()} />}
      <Loaded query={services}>{list => <Browse services={list} connections={connections.data ?? []} owner={owner} />}</Loaded>
    </Screen>
  );
}

function Browse({ services, connections, owner }: { services: Service[]; connections: Connection[]; owner?: string }) {
  const router = useRouter();
  const [search, setSearch] = useState("");
  const word = useDeferredValue(search).trim().toLowerCase();
  const signIn = useSignIn(id => router.push(`/connections/${id}`));
  const want = useChange((input: { service?: string; name?: string }) => connect.want(input), result => { setSearch(""); notify.success(`Noted. You hear from us about ${result.name}.`); });
  const found = services.filter(item => `${item.name} ${item.description} ${item.category}`.toLowerCase().includes(word));
  const mine = (slug: string) => connections.find(item => item.service === slug && (owner ? item.owner.uuid === owner : item.access === "owner"));
  const card = (item: Service) => {
    const connection = mine(item.slug);
    const again = connection?.account?.sign_in_again;
    return (
      <li key={item.slug} className={styles.service}>
        <ServiceTile name={item.name} />
        <div><SiliconLink href={`/services/${item.slug}`}>{item.name}</SiliconLink><p>{item.description}</p></div>
        {connection && signInWorks(connection.account) ? <ButtonLink size="sm" variant="ghost" href={`/connections/${connection.id}`}>Connected</ButtonLink>
          : item.ready || connection ? <Button size="sm" variant="secondary" aria-label={again ? `Sign in again: ${item.name}` : `Connect ${item.name}`} loading={signIn.busy === item.slug} disabled={signIn.busy !== null} onClick={() => signIn.run(item.slug, connection ? signInAgain(connection) : connectService(item.slug, { owner }), !item.own_app && !again)}>{again ? "Sign in again" : "Connect"}</Button>
          : item.address ? <ButtonLink size="sm" variant="secondary" aria-label={`Set up ${item.name}`} href={`/services/${item.slug}`}>Set up</ButtonLink>
          : item.requested ? <Badge>You asked for it</Badge>
          : <Button size="sm" variant="ghost" aria-label={`Ask for it: ${item.name}`} loading={want.isPending && want.variables.service === item.slug} onClick={() => want.mutate({ service: item.slug })}>Ask for it</Button>}
      </li>
    );
  };
  const ready = found.filter(item => item.ready || item.address || mine(item.slug));
  const later = found.filter(item => !ready.includes(item));
  return (
    <>
      <Section title="Connect a service" text="Press Connect and sign in. Nobody can use it until you allow it.">
        <SearchField label="Search services" hideLabel placeholder="Gmail, Notion, GitHub…" value={search} onValueChange={setSearch} />
        {signIn.note}
        {signIn.error && <Failure error={signIn.error} />}
        {ready.length > 0 && <ul role="list" className={styles.services}>{ready.map(card)}</ul>}
      </Section>
      {later.length > 0 && <Section title="Not ready yet" text="Ask for one and you get a Ting as soon as you can connect it."><ul role="list" className={styles.services}>{later.map(card)}</ul></Section>}
      <Section title="Something else?" text="Tell us which service you miss. We add what most people ask for.">
        <form className={styles.inline} onSubmit={event => { event.preventDefault(); want.mutate({ name: search.trim() }); }}>
          <Input label="Name of the service" value={search} onChange={event => setSearch(event.target.value)} required maxLength={60} placeholder="Acme Mail" />
          <Button type="submit" variant="secondary" loading={want.isPending && want.variables.service === undefined} disabled={!search.trim()}>Ask for it</Button>
        </form>
        <p className={styles.quiet}>You know the address of an MCP server? <SiliconLink href={`/connections/new${owner ? `?owner=${encodeURIComponent(owner)}` : ""}`}>Add it yourself</SiliconLink>, or look through <SiliconLink href="/directory">what others published</SiliconLink>.</p>
      </Section>
    </>
  );
}

/**
 * The fields for an OAuth app of somebody's own, for `service`, and for their own server where `address` says what it looks like.
 * shortcut: only Slack has its steps here, move them to the catalog's `steps` when a second provider needs some.
 */
export function OwnApp({ service, permissions, busy, address, onSubmit }: { service: string | null; permissions: Permission[]; busy: boolean; address?: string; onSubmit: (app: { url?: string; client_id: string; client_secret?: string }) => void }) {
  const [app, setApp] = useState({ url: "", client_id: "", client_secret: "" });
  const discovery = useQuery({ queryKey: ["discovery"], queryFn: connect.discovery, staleTime: Infinity });
  const callback = discovery.data?.callback_url;
  function submit(event: FormEvent) {
    event.preventDefault();
    onSubmit({ ...(address ? { url: app.url.trim() } : {}), client_id: app.client_id.trim(), ...(app.client_secret ? { client_secret: app.client_secret.trim() } : {}) });
  }
  return (
    <form className={styles.form} onSubmit={submit}>
      {service === "slack" ? (
        <ol className={styles.steps}>
          <li>{callback ? <a href={slackAppLink(permissions, callback)} target="_blank" rel="noopener noreferrer">Open Slack’s form for a new app</a> : "Open Slack’s form for a new app"}. It is filled in already.</li>
          <li>Choose your workspace and create the app. Slack may ask an admin of the workspace to allow it.</li>
          <li>In the app’s settings, open Basic Information. Copy the client ID and the client secret into the fields below.</li>
          <li>Press “Sign in with my app”, and allow it on Slack’s page.</li>
        </ol>
      ) : (
        <Notice title="Create an OAuth app with this callback address" action={callback && <><code className={styles.address}>{callback}</code><CopyButton value={callback} label="Copy the callback address" iconOnly variant="plain" /></>}>
          You find it in the provider’s developer settings. From then on, this connection signs in with your app instead of ours.
        </Notice>
      )}
      {address && <Input label="Server address" type="url" value={app.url} onChange={event => setApp({ ...app, url: event.target.value })} required autoComplete="off" description={`It looks like ${address}`} />}
      <div className={styles.formRow}>
        <Input label="Client ID" value={app.client_id} onChange={event => setApp({ ...app, client_id: event.target.value })} required autoComplete="off" />
        <Input label="Client secret" type="password" value={app.client_secret} onChange={event => setApp({ ...app, client_secret: event.target.value })} autoComplete="new-password" description="Leave it empty if the provider gave you none." />
      </div>
      <div className={styles.actions}><Button type="submit" size="sm" variant="secondary" loading={busy}>Sign in with my app</Button></div>
    </form>
  );
}

export function ServicePage() {
  const { slug } = useParams<{ slug: string }>();
  const query = useQuery({ queryKey: ["services", slug], queryFn: () => connect.service(slug) });
  return (
    <Screen title={query.data?.name ?? "Service"} parent={{ label: "Services", href: "/connections" }}>
      <Loaded query={query}>{service => <ServiceView service={service} />}</Loaded>
    </Screen>
  );
}
function ServiceView({ service }: { service: Service }) {
  const router = useRouter();
  const connections = useQuery({ queryKey: ["connections"], queryFn: connect.connections });
  const me = useQuery({ queryKey: ["me"], queryFn: connect.me });
  const mine = connections.data?.filter(item => item.service === service.slug && item.access === "owner") ?? [];
  const signIn = useSignIn(id => router.push(`/connections/${id}`));
  const want = useChange(() => connect.want({ service: service.slug }), "Noted. You get a Ting when it is ready.");
  const unwant = useChange(() => connect.unwant(service.slug), "You no longer wait for it");
  const slack = service.slug === "slack";
  return (
    <>
      <div className={styles.head}><ServiceTile name={service.name} size="lg" /><div><p>{service.description}</p></div></div>
      {signIn.note}
      {signIn.error && <Failure error={signIn.error} />}
      {mine.length > 0 && <Box>{mine.map(item => <ConnectionRow key={item.id} item={item} signIn={signIn} />)}</Box>}
      {service.address ? (
        <Section title={`Connect your own ${service.name}`} text={`Every ${service.name} customer has their own address and keys. An admin of your ${service.name} sets this up once.`}>
          <ol className={styles.steps}>{service.steps?.map(step => <li key={step}>{step}</li>)}</ol>
          <OwnApp service={service.slug} permissions={service.permissions} address={service.address} busy={signIn.busy === "own"} onSubmit={app => signIn.run("own", connectService(service.slug, app))} />
        </Section>
      ) : <><div className={styles.actions}>
        {service.ready || me.data?.admin && service.own_app ? (
          <Button variant={mine.length > 0 ? "secondary" : "primary"} loading={signIn.busy === "connect"} onClick={() => signIn.run("connect", connectService(service.slug, { another: mine.length > 0 }), !service.own_app)}>{mine.length > 0 ? "Connect another account" : `Connect ${service.name}`}</Button>
        ) : service.requested ? <><Badge>You asked for it</Badge><Button size="sm" variant="ghost" loading={unwant.isPending} onClick={() => unwant.mutate()}>Never mind</Button></> : <Button loading={want.isPending} onClick={() => want.mutate()}>{`Ask for ${service.name}`}</Button>}
      </div>
      {!service.ready && <p className={styles.quiet}>{service.requested ? "You get a Ting as soon as you can connect it." : "It is not ready yet. Ask for it, and you get a Ting as soon as you can connect it."}</p>}
      {slack && service.ready && <p className={styles.quiet}>This works for the Team of Silicons workspace. For any other Slack workspace, use an app of your own, as described below.</p>}</>}
      {service.permissions.length > 0 && (
        <Section title="What you can allow" text="Each Silicon gets only what you switch on, and you can change it at any time.">
          <Box>{service.permissions.map(item => <Row key={item.id} title={item.name} note={item.description} />)}</Box>
        </Section>
      )}
      {service.own_app && !service.address && (
        <details className={styles.section} open={slack}>
          <summary className={styles.quiet}>{slack ? "Connect another Slack workspace with an app of your own" : "Advanced: use an OAuth app of your own"}</summary>
          <OwnApp service={service.slug} permissions={service.permissions} busy={signIn.busy === "own"} onSubmit={app => signIn.run("own", connectService(service.slug, { ...app, another: mine.some(item => signInWorks(item.account)) }))} />
        </details>
      )}
    </>
  );
}
