"use client";
/** MCPs that others published, your own MCPs with their release, and the review of public releases. */
import { useParams, useRouter, useSearchParams } from "next/navigation";
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { ConfirmMorph } from "@teamofsilicons/silicon-ui/confirm-morph";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import { Input } from "@teamofsilicons/silicon-ui/input";
import { SiliconLink } from "@teamofsilicons/silicon-ui/provider";
import { RadioCards } from "@teamofsilicons/silicon-ui/radio-cards";
import { Select } from "@teamofsilicons/silicon-ui/select";
import { Textarea } from "@teamofsilicons/silicon-ui/textarea";
import { ServiceTile } from "@/components/brand";
import { CatalogBrowser } from "@/components/catalog";
import { catalogItem } from "@/lib/catalog-item";
import { safeLink } from "@/lib/format";
import { connect, type AuthMode, type Entry, type EntryInput, type Release } from "@/lib/connect";
import { notify } from "@/lib/notify";
import { PersonPicker } from "./people";
import { Ago, Box, Failure, Loaded, Row, Screen, Section, Who, styles, useChange } from "./ui";

export function Directory() {
  const query = useQuery({ queryKey: ["directory"], queryFn: connect.directory });
  const owner = useSearchParams().get("owner");
  return (
    <Screen title="More MCPs" actions={<ButtonLink size="sm" variant="secondary" href={`/connections/new${owner ? `?owner=${encodeURIComponent(owner)}` : ""}`}>Add by address</ButtonLink>}>
      <p className={styles.quiet}>Servers that Carbons and Silicons published, and the open source ones from the community. We do not run or check most of them. For Gmail, Notion and the like, use <SiliconLink href="/connections">Services</SiliconLink>.</p>
      <Loaded query={query}>{entries => <div><CatalogBrowser entries={entries.filter(entry => !entry.featured).map(catalogItem)} base={`/connections/new?${owner ? `owner=${encodeURIComponent(owner)}&` : ""}entry=`} /></div>}</Loaded>
    </Screen>
  );
}

function ReleaseBadge({ release }: { release?: Release }) {
  if (!release) return <Badge>Only shared by you</Badge>;
  if (release.status === "requested") return <><Badge tone="warning">In review</Badge>{release.live && <Badge tone="success">Public</Badge>}</>;
  if (release.live) return <Badge tone="success">Public</Badge>;
  return <Badge tone={release.status === "rejected" ? "danger" : "neutral"}>{release.status === "rejected" ? "Not released" : "Withdrawn"}</Badge>;
}

export function Mine() {
  const query = useQuery({ queryKey: ["directory"], queryFn: connect.directory });
  return (
    <Screen title="My MCPs" actions={<ButtonLink size="sm" href="/mine/new">Add an MCP</ButtonLink>}>
      <p className={styles.quiet}>MCPs you built or found. Each works for you right away. Share it with people you choose, or ask for a public release, which our team reviews.</p>
      <Loaded query={query}>
        {entries => {
          const mine = entries.filter(entry => entry.can_manage);
          return mine.length === 0 ? <EmptyState title="None yet" description="Add an MCP by its address or command. You can release it to everybody later." action={<ButtonLink size="sm" href="/mine/new">Add an MCP</ButtonLink>} /> : (
            <Box>{mine.map(entry => <Row key={entry.id} href={`/mine/${entry.id}`} lead={<ServiceTile name={entry.name} service="" />} title={entry.name} note={entry.description} clamp end={<ReleaseBadge release={entry.release} />} />)}</Box>
          );
        }}
      </Loaded>
    </Screen>
  );
}

const BLANK: EntryInput = { name: "", description: "", category: "Other", source_url: null, template: { transport: "http", url: "", command: null, args: [], auth_mode: "per-user" } };

export function EditEntry() {
  const { id } = useParams<{ id?: string }>();
  const query = useQuery({ queryKey: ["entry", id], queryFn: () => connect.entry(id!), enabled: id !== undefined });
  return (
    <Screen title={id ? query.data?.name ?? "MCP" : "Add an MCP"} parent={{ label: "My MCPs", href: "/mine" }} actions={query.data && <ButtonLink size="sm" variant="secondary" href={`/connections/new?entry=${encodeURIComponent(query.data.id)}`}>Connect</ButtonLink>}>
      {id ? <Loaded query={query}>{entry => entry.can_manage ? <><ReleaseSection entry={entry} /><EntryForm key={entry.version} entry={entry} /><Sharing entry={entry} /><Remove entry={entry} /></> : <Alert title="Somebody else looks after this MCP">You can connect it, but not change it.</Alert>}</Loaded> : <EntryForm />}
    </Screen>
  );
}

function EntryForm({ entry }: { entry?: Entry }) {
  const router = useRouter();
  const directory = useQuery({ queryKey: ["directory"], queryFn: connect.directory });
  const [form, setForm] = useState<EntryInput>(entry ?? BLANK);
  const template = form.template ?? BLANK.template!;
  const [command, setCommand] = useState([template.command, ...template.args].filter(Boolean).join("\n"));
  const set = (change: Partial<EntryInput>) => setForm({ ...form, ...change });
  const setTemplate = (change: Partial<typeof template>) => set({ template: { ...template, ...change } });
  const local = template.transport === "stdio";
  const save = useChange(() => {
    const [program = null, ...args] = command.split("\n").map(line => line.trim()).filter(Boolean);
    const input: EntryInput = {
      name: form.name.trim(), description: form.description.trim(), category: form.category, source_url: form.source_url?.trim() || null,
      template: local ? { ...template, url: null, command: program, args } : { ...template, url: template.url?.trim() ?? "", command: null, args: [] },
    };
    return entry ? connect.saveEntry(entry.id, input, entry.version) : connect.addEntry(input);
  }, saved => { notify.success(entry ? "Saved" : "Added"); if (!entry) router.push(`/mine/${saved.id}`); }, true);
  const categories = [...new Set([...(directory.data ?? []).filter(item => item.featured).map(item => item.category), "Other", form.category])];
  return (
    <form className={styles.form} onSubmit={event => { event.preventDefault(); save.mutate(); }}>
      <div className={styles.formRow}>
        <Input label="Name" value={form.name} onChange={event => set({ name: event.target.value })} required maxLength={100} />
        <Select label="Category" value={form.category} onValueChange={category => set({ category })} options={categories.map(value => ({ value, label: value }))} />
      </div>
      <Textarea label="What it does" rows={3} value={form.description} onChange={event => set({ description: event.target.value })} required maxLength={2000} description="One or two plain sentences. This is what everybody reads in the catalog." />
      <RadioCards aria-label="Where it runs" value={template.transport} onValueChange={value => setTemplate({ transport: value as "http" | "stdio" })} options={[
        { value: "http", label: "At an address", description: "A server on the internet." },
        { value: "stdio", label: "On the user’s computer", description: "A program that their computer starts." },
      ]} />
      {local ? <Textarea label="Command" rows={3} value={command} onChange={event => setCommand(event.target.value)} required placeholder={"npx\n-y\n@you/your-mcp"} description="The program on the first line, then one argument per line. Never put keys here." />
        : <Input label="Server address" type="url" value={template.url ?? ""} onChange={event => setTemplate({ url: event.target.value })} required placeholder="https://mcp.example.com/mcp" />}
      <div className={styles.formRow}>
        <Select label="Account" value={template.auth_mode} onValueChange={value => setTemplate({ auth_mode: value as AuthMode })} options={[{ value: "per-user", label: "Needs an account with the provider" }, { value: "none", label: "No account needed" }]} />
        <Input label="Its own page (optional)" type="url" value={form.source_url ?? ""} onChange={event => set({ source_url: event.target.value })} placeholder="https://github.com/you/your-mcp" />
      </div>
      {save.error && <Failure error={save.error} />}
      <div className={styles.actions}><Button type="submit" size="sm" loading={save.isPending}>{entry ? "Save" : "Add"}</Button></div>
    </form>
  );
}

function ReleaseSection({ entry }: { entry: Entry }) {
  const { release } = entry;
  const [message, setMessage] = useState("");
  const ask = useChange(() => connect.release(entry.id, message.trim()), "Sent for review", true);
  const withdraw = useChange(() => connect.withdraw(entry.id), "Withdrawn");
  const waiting = release?.status === "requested";
  return (
    <Section title="Public release" action={<span className={styles.actions}><ReleaseBadge release={release} /></span>}>
      {release && release.status !== "requested" && release.reviewed_at && (
        <Alert tone={release.status === "approved" ? "success" : "warning"} title={release.status === "approved" ? "Our team approved this release" : "Our team did not release it yet"}>{release.note || (release.status === "rejected" ? "Change it, then ask again." : "Everybody finds it in the catalog.")}</Alert>
      )}
      {waiting ? <Alert title="Our team is looking at it">You sent it <Ago at={release.requested_at} />. A Ting brings you the answer.</Alert> : (
        <form className={styles.form} onSubmit={event => { event.preventDefault(); ask.mutate(); }}>
          <Textarea label={release?.live ? "Release your latest changes: what changed?" : "Tell the reviewers about it"} rows={2} value={message} onChange={event => setMessage(event.target.value)} required maxLength={1000} placeholder="Who runs it, what it is for and how to try it" description="Save your changes first: exactly what is saved goes to review." />
          {ask.error && <Failure error={ask.error} />}
          <div className={styles.actions}><Button type="submit" size="sm" variant="secondary" loading={ask.isPending}>Request public release</Button></div>
        </form>
      )}
      {(waiting || release?.live) && <div className={styles.actions}><ConfirmMorph label={waiting ? "Withdraw the request" : "Take it out of the catalog"} prompt="Withdraw it?" confirmLabel="Withdraw" onConfirm={() => withdraw.mutateAsync()} /></div>}
    </Section>
  );
}

function Sharing({ entry }: { entry: Entry }) {
  const grants = useQuery({ queryKey: ["entry-grants", entry.id], queryFn: () => connect.entryGrants(entry.id) });
  const [who, setWho] = useState("");
  const share = useChange(() => connect.shareEntry(entry.id, who), () => { setWho(""); notify.success("Shared"); }, true);
  const stop = useChange((account: string) => connect.unshareEntry(entry.id, account), "No longer shared");
  return (
    <Section title="Shared with" text="They find it in their catalog and connect it with their own account.">
      <Loaded query={grants}>{items => items.length > 0 ? <Box>{items.map(grant => <Row key={grant.account.uuid} title={<Who account={grant.account} />} end={<ConfirmMorph label="Remove" confirmLabel="Remove" prompt="Stop sharing?" onConfirm={() => stop.mutateAsync(grant.account.uuid)} />} />)}</Box> : null}</Loaded>
      <form className={styles.form} onSubmit={event => { event.preventDefault(); share.mutate(); }}>
        <PersonPicker label="Share with" value={who} onChange={setWho} groups />
        {share.error && <Failure error={share.error} />}
        <div className={styles.actions}><Button type="submit" size="sm" variant="secondary" disabled={!who} loading={share.isPending}>Share</Button></div>
      </form>
    </Section>
  );
}

function Remove({ entry }: { entry: Entry }) {
  const router = useRouter();
  const remove = useChange(() => connect.removeEntry(entry.id), () => { notify.success(`${entry.name} deleted`); router.push("/mine"); });
  return <Section title="Delete" text="It leaves the catalog for everybody. Connections that were made from it keep working."><div className={styles.actions}><ConfirmMorph label="Delete MCP" prompt={`Delete ${entry.name}?`} confirmMode="hold" onConfirm={() => remove.mutateAsync()} /></div></Section>;
}

export function Review() {
  const query = useQuery({ queryKey: ["reviews"], queryFn: connect.reviews });
  return (
    <Screen title="Review">
      <Loaded query={query}>{entries => entries.length === 0 ? <EmptyState title="Nothing to review" description="Requests for a public release show here, and a Ting tells you." /> : entries.map(entry => <ReviewCard key={`${entry.id}:${entry.version}`} entry={entry} />)}</Loaded>
    </Screen>
  );
}

function ReviewCard({ entry }: { entry: Entry }) {
  const [note, setNote] = useState("");
  const answer = useChange((approve: boolean) => connect.review(entry.id, { approve, version: entry.version, note: note.trim() }), "Answer sent", true);
  const source = safeLink(entry.source_url);
  const { template } = entry;
  return (
    <article className={styles.card}>
      <div className={styles.head}><ServiceTile name={entry.name} service="" size="lg" /><div><h2 style={{ font: "var(--h3)" }}>{entry.name}</h2><p className={styles.quiet}>{entry.description}</p></div></div>
      {entry.release?.message && <blockquote className={styles.quote} style={{ margin: 0 }}>{entry.release.message}</blockquote>}
      <dl className={styles.facts}>
        <div><dt>From</dt><dd>{entry.owner && <Who account={entry.owner} />}</dd></div>
        <div><dt>{template?.transport === "stdio" ? "Command" : "Address"}</dt><dd><code>{template?.url ?? [template?.command, ...(template?.args ?? [])].join(" ")}</code></dd></div>
        <div><dt>Account</dt><dd>{template?.auth_mode === "none" ? "Not needed" : "Needed"}</dd></div>
        <div><dt>Category</dt><dd>{entry.category}</dd></div>
        <div><dt>Its page</dt><dd>{source ? <a href={source} target="_blank" rel="noopener noreferrer nofollow">{source}</a> : "None given"}</dd></div>
        <div><dt>Sent</dt><dd><Ago at={entry.release?.requested_at} /></dd></div>
      </dl>
      <Input label="Note to them" value={note} onChange={event => setNote(event.target.value)} maxLength={1000} description="Needed when you reject it: say what to change." />
      {answer.error && <Failure error={answer.error} />}
      <div className={styles.actions}>
        <Button size="sm" loading={answer.isPending && answer.variables} disabled={answer.isPending} onClick={() => answer.mutate(true)}>Release to everybody</Button>
        <Button size="sm" variant="secondary" loading={answer.isPending && !answer.variables} disabled={answer.isPending || !note.trim()} onClick={() => answer.mutate(false)}>Reject</Button>
        <ButtonLink size="sm" variant="ghost" href={`/connections/new?entry=${encodeURIComponent(entry.id)}`}>Try it</ButtonLink>
      </div>
    </article>
  );
}
