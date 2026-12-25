"use client";
/** Connections: everything you can use, and adding one. */
import { useRouter, useSearchParams } from "next/navigation";
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import { Input } from "@teamofsilicons/silicon-ui/input";
import { RadioCards } from "@teamofsilicons/silicon-ui/radio-cards";
import { Select } from "@teamofsilicons/silicon-ui/select";
import { Textarea } from "@teamofsilicons/silicon-ui/textarea";
import { ServiceTile } from "@/components/brand";
import { connect, connectionName, managedGroups, type AuthMode, type Connection, type Entry } from "@/lib/connect";
import { plural, safeLink } from "@/lib/format";
import { Box, ConnectionTile, Failure, Loaded, Notice, Row, Screen, Section, nameOf, styles, useChange } from "./ui";

export function StatusBadge({ status }: { status: string }) {
  if (status === "ready") return <Badge tone="success">Ready</Badge>;
  if (status === "authentication_required") return <Badge tone="warning">Sign-in needed</Badge>;
  return <Badge>Offline</Badge>;
}
const ConnectionRow = ({ item }: { item: Connection }) => (
  <Row
    href={`/connections/${item.id}${item.status === "authentication_required" && item.can_manage ? "/account" : ""}`}
    lead={<ConnectionTile name={item.name} />}
    title={item.name}
    note={item.description || (item.allowed_tools ? `${plural(item.allowed_tools.length, "tool")} approved for you` : "No description")}
    clamp
    end={<StatusBadge status={item.status} />}
  />
);

export function Connections() {
  const query = useQuery({ queryKey: ["connections"], queryFn: connect.connections });
  const requests = useQuery({ queryKey: ["requests"], queryFn: connect.requests });
  const waiting = requests.data?.filter(request => request.can_decide && request.status === "pending") ?? [];
  return (
    <Screen title="Connections" actions={<ButtonLink size="sm" href="/directory">Add a connection</ButtonLink>}>
      {waiting.length > 0 && (
        <Notice
          title={waiting.length === 1 ? `${nameOf(waiting[0]!.requester)} asks to use ${waiting[0]!.connection_name}` : `${waiting.length} requests wait for your answer`}
          action={<ButtonLink size="sm" href={waiting.length === 1 ? `/requests/${waiting[0]!.id}` : "/requests"}>{waiting.length === 1 ? "Answer it" : "See them"}</ButtonLink>}
        >
          {waiting.length === 1 && waiting[0]!.reason}
        </Notice>
      )}
      <Loaded query={query}>
        {items => {
          const groups = new Map<string, Connection[]>();
          for (const item of items) {
            const title = item.access === "owner" ? "Yours" : ["organization", "team"].includes(item.owner.kind) ? nameOf(item.owner) : item.access === "custodian" ? "Your Silicons’" : "Shared with you";
            groups.set(title, [...(groups.get(title) ?? []), item]);
          }
          if (items.length === 0) {
            return <EmptyState title="Connect your first tool" description="Choose a service such as GitHub or Gmail, sign in once, then decide which of your Silicons may use it." action={<ButtonLink href="/directory">Browse the catalog</ButtonLink>} />;
          }
          const order = ["Yours", "Your Silicons’"];
          return [...groups].sort(([a], [b]) => (order.indexOf(b) - order.indexOf(a)) || a.localeCompare(b)).map(([title, list]) => (
            <Section key={title} title={title}><Box>{list.map(item => <ConnectionRow key={item.id} item={item} />)}</Box></Section>
          ));
        }}
      </Loaded>
    </Screen>
  );
}

const MODES = [
  { value: "shared", label: "One account for everybody I allow", description: "You sign in once. Silicons and Carbons you approve work through that account, within the tools you allow." },
  { value: "per-user", label: "Everybody uses their own account", description: "Each Carbon and Silicon signs in with the provider themselves." },
  { value: "none", label: "No account needed", description: "The server is open, or it runs on your computer with its own sign-in." },
];

export function NewConnection() {
  const params = useSearchParams();
  const id = params.get("entry") ?? "";
  const entry = useQuery({ queryKey: ["entry", id], queryFn: () => connect.entry(id), enabled: id !== "" });
  return (
    <Screen title={entry.data ? `Connect ${entry.data.name}` : "Add a connection"} parent={{ label: "Catalog", href: "/directory" }}>
      {id ? <Loaded query={entry}>{data => <Setup key={data.id} entry={data} owner={params.get("owner")} />}</Loaded> : <Setup owner={params.get("owner")} />}
    </Screen>
  );
}

function Setup({ entry, owner: startOwner }: { entry?: Entry; owner: string | null }) {
  const router = useRouter();
  const template = entry?.template;
  const work = useQuery({ queryKey: ["work"], queryFn: connect.work });
  const hosts = useQuery({ queryKey: ["hosts"], queryFn: connect.hosts });
  const groups = managedGroups(work.data);
  const own = hosts.data?.filter(host => host.can_manage) ?? [];
  const [transport, setTransport] = useState<"http" | "stdio">(template?.transport ?? "http");
  const [name, setName] = useState(entry ? connectionName(entry.name) : "");
  const [url, setUrl] = useState(template?.url ?? "");
  const [host, setHost] = useState("");
  const [command, setCommand] = useState([template?.command, ...(template?.args ?? [])].filter(Boolean).join("\n"));
  const [mode, setMode] = useState<AuthMode>(template?.auth_mode === "none" ? "none" : "shared");
  const [owner, setOwner] = useState(startOwner ?? "me");
  const [open, setOpen] = useState(false);
  const group = groups.find(item => item.value === owner);
  const local = transport === "stdio";
  const create = useChange(() => {
    const [program, ...args] = command.split("\n").map(line => line.trim()).filter(Boolean);
    return connect.create({
      name: name.trim(), description: entry?.description.slice(0, 1000) ?? "", transport, auth_mode: mode,
      ...(local ? { command: program, args, host_id: host || own[0]?.id } : { url: url.trim(), args: [] }),
      ...(group ? { owner: group.value, visibility: open ? group.value : "invited" } : { visibility: open ? "circle" : "invited" }),
    });
  }, connection => router.push(`/connections/${connection.id}${mode === "none" ? "" : "/account"}`), true);
  const source = safeLink(entry?.source_url);
  return (
    <form className={styles.form} onSubmit={event => { event.preventDefault(); create.mutate(); }}>
      {entry && (
        <div className={styles.head}>
          <ServiceTile name={entry.name} service={entry.featured ? entry.name : ""} size="lg" />
          <div><p className={styles.quiet}>{entry.description}</p>{source && <p className={styles.quiet}><a href={source} target="_blank" rel="noopener noreferrer nofollow">{new URL(source).host}</a></p>}</div>
        </div>
      )}
      {!template && (
        <RadioCards aria-label="Where it runs" value={transport} onValueChange={value => setTransport(value as "http" | "stdio")} options={[
          { value: "http", label: "At an address", description: "A server on the internet. Its own page gives you the URL." },
          { value: "stdio", label: "On my computer", description: "A program that your computer starts." },
        ]} />
      )}
      {entry && !template && <Alert title="This listing has no ready setup">Look up its address or command on its own page, then enter it here.</Alert>}
      {groups.length > 0 && (
        <Select label="Who it belongs to" value={owner} onValueChange={setOwner} options={[{ value: "me", label: "Me" }, ...groups.map(item => ({ value: item.value, label: `${item.name} (${item.type})` }))]} />
      )}
      <div className={styles.formRow}>
        <Input label="Name" value={name} onChange={event => setName(event.target.value)} required maxLength={80} pattern="[A-Za-z0-9_\-]+" title="Letters, digits, - and _" description="How Silicons call it. Letters, digits, - and _." />
        {!local && <Input label="Server address" type="url" value={url} onChange={event => setUrl(event.target.value)} required readOnly={Boolean(template?.url)} placeholder="https://mcp.example.com/mcp" />}
      </div>
      {local && (own.length === 0 ? (
        <Notice tone="warning" title="Register your computer first" action={<ButtonLink size="sm" variant="secondary" href="/hosts">Set up a computer</ButtonLink>}>This MCP runs on your own machine. Set the machine up once, then come back.</Notice>
      ) : (
        <div className={styles.formRow}>
          <Select label="Computer" value={host || own[0]!.id} onValueChange={setHost} options={own.map(item => ({ value: item.id, label: item.name }))} />
          <CommandField value={command} onChange={setCommand} />
        </div>
      ))}
      {template?.auth_mode !== "none" && (
        <fieldset className={styles.fieldset}>
          <legend className={styles.legend}>Whose account it uses</legend>
          <RadioCards layout="list" aria-label="Whose account it uses" value={mode} onValueChange={value => setMode(value as AuthMode)} options={template ? MODES.slice(0, 2) : MODES} />
        </fieldset>
      )}
      <fieldset className={styles.fieldset}>
        <legend className={styles.legend}>Who can use it at first</legend>
        <RadioCards layout="list" aria-label="Who can use it at first" value={open ? "open" : "ask"} onValueChange={value => setOpen(value === "open")} options={group ? [
          { value: "open", label: `Everybody in ${group.name}` },
          { value: "ask", label: "Only admins, and who they allow", description: "Everybody else asks for the tools they need." },
        ] : [
          { value: "ask", label: "Only me", description: "Your Silicons ask for the tools they need, and you approve or reject each one." },
          { value: "open", label: "My Silicons too", description: "They can use every tool right away." },
        ]} />
      </fieldset>
      {create.error && <Failure error={create.error} />}
      <div className={styles.actions}><Button type="submit" loading={create.isPending} disabled={local && own.length === 0}>{mode === "none" ? "Add connection" : "Continue"}</Button></div>
    </form>
  );
}

const CommandField = ({ value, onChange }: { value: string; onChange: (value: string) => void }) => (
  <Textarea label="Command" rows={3} value={value} onChange={event => onChange(event.target.value)} required placeholder={"/usr/local/bin/notes-mcp\n--read-only"} description="The program’s full path on the first line, then one argument per line. Keep keys out of it." />
);
