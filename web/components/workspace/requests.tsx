"use client";
/** Permission requests: answering them, and asking. */
import { useParams, useRouter, useSearchParams } from "next/navigation";
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Badge, type BadgeTone } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { Checkbox } from "@teamofsilicons/silicon-ui/checkbox";
import { ConfirmMorph } from "@teamofsilicons/silicon-ui/confirm-morph";
import { CopyButton } from "@teamofsilicons/silicon-ui/copy-button";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import { Input } from "@teamofsilicons/silicon-ui/input";
import { Select } from "@teamofsilicons/silicon-ui/select";
import { Textarea } from "@teamofsilicons/silicon-ui/textarea";
import { connect, signInWorks, titleOf, type PermissionRequest, type RequestedTool, type ToolSummary } from "@/lib/connect";
import { plural } from "@/lib/format";
import { ConfirmationRow, useConfirmations } from "./confirmations";
import { PermissionSwitches, connectService, signInAgain, useSignIn } from "./services";
import { Ago, Box, ConnectionTile, Failure, Loaded, Notice, Row, Screen, Section, Who, nameOf, styles, useChange } from "./ui";

const STATUS: Record<PermissionRequest["status"], [string, BadgeTone]> = {
  pending: ["Waiting", "warning"], approved: ["Allowed", "success"], partly_approved: ["Partly allowed", "info"], rejected: ["Not allowed", "neutral"], cancelled: ["Cancelled", "neutral"],
};
const StatusChip = ({ status }: { status: PermissionRequest["status"] }) => <Badge tone={STATUS[status][1]}>{STATUS[status][0]}</Badge>;
const WORDS = { pending: "Waiting", approved: "Allowed", rejected: "Not allowed" };
/** "Read, Send", or how many tools. */
const wants = (tools: RequestedTool[]) => (tools.some(tool => tool.tool === "*") ? "Everything" : tools.every(tool => tool.name) ? tools.map(tool => tool.name).join(", ") : plural(tools.length, "tool"));

export function Requests() {
  const query = useQuery({ queryKey: ["requests"], queryFn: connect.requests, refetchInterval: 60_000 });
  const confirmations = useConfirmations();
  return (
    <Screen title="Requests" actions={<ButtonLink size="sm" variant="secondary" href="/requests/new">Ask for a permission</ButtonLink>}>
      <Loaded query={query}>
        {items => {
          const row = (item: PermissionRequest) => (
            <Row key={item.id} href={`/requests/${item.id}`} lead={<ConnectionTile name={item.service ?? item.connection_name} />} title={`${nameOf(item.requester)} asks to use ${item.can_decide ? "your " : ""}${item.connection_name}`} note={`${wants(item.tools)}. ${item.reason}`} clamp end={<><StatusChip status={item.status} /><Ago at={item.updated_at} /></>} />
          );
          const waiting = items.filter(item => item.status === "pending" && item.can_decide);
          const rest = items.filter(item => !waiting.includes(item));
          const confirm = confirmations.data ?? [];
          return (
            <>
              {confirmations.error && <Failure error={confirmations.error} retry={() => void confirmations.refetch()} />}
              <Section title="Waiting for your answer">
                {waiting.length + confirm.length > 0 ? <Box>{confirm.map(item => <ConfirmationRow key={item.id} item={item} />)}{waiting.map(row)}</Box> : <EmptyState title="Nothing to answer" description="When a Silicon or Carbon asks to use one of your connections, it shows here and a Ting tells you." />}
              </Section>
              {rest.length > 0 && <Section title="Everything else"><Box>{rest.map(row)}</Box></Section>}
            </>
          );
        }}
      </Loaded>
    </Screen>
  );
}

export function RequestPage() {
  const { id } = useParams<{ id: string }>();
  const query = useQuery({ queryKey: ["requests", id], queryFn: () => connect.request(id) });
  return (
    <Screen title="Permission request" parent={{ label: "Requests", href: "/requests" }} actions={query.data && <StatusChip status={query.data.status} />}>
      <Loaded query={query}>{request => <Answer key={request.updated_at} request={request} />}</Loaded>
    </Screen>
  );
}

/** What is asked for, as one line per switch. */
const lines = (tools: RequestedTool[]) => tools.map(tool => ({
  id: tool.tool,
  name: tool.tool === "*" ? "Everything" : tool.name || tool.tool,
  description: tool.tool === "*" ? "Every tool, now and later, also those that change or delete things." : `${tool.read_only ? "Reads only. " : ""}${tool.description}`,
}));

function Answer({ request }: { request: PermissionRequest }) {
  const me = useQuery({ queryKey: ["me"], queryFn: connect.me });
  const connections = useQuery({ queryKey: ["connections"], queryFn: connect.connections, enabled: request.service !== null && request.can_decide });
  const pending = request.tools.filter(tool => tool.status === "pending");
  const deciding = request.status === "pending" && request.can_decide;
  const [on, setOn] = useState(() => pending.map(tool => tool.tool));
  const [note, setNote] = useState("");
  const [picked, setPicked] = useState("");
  const signIn = useSignIn();
  // A service is asked for by name: its owner may have to connect it first, or has several accounts to choose from.
  const own = connections.data?.filter(item => item.service === request.service && item.owner.uuid === request.owner.uuid && item.auth_mode !== "per-user") ?? [];
  const usable = own.filter(item => signInWorks(item.account));
  const again = own[0]?.account?.sign_in_again;
  const missing = deciding && request.service !== null && connections.data !== undefined && usable.length === 0;
  const decide = useChange(({ allow, block }: { allow: boolean; block?: boolean }) => connect.decide(request.id, {
    decisions: Object.fromEntries(pending.map(tool => [tool.tool, allow && on.includes(tool.tool)])), note: note.trim(), block,
    ...(allow && request.service ? { connection: picked || usable[0]?.id } : {}),
  }), "Answer sent", true);
  const cancel = useChange(() => connect.cancelRequest(request.id), "Request cancelled");
  const who = nameOf(request.requester);
  return (
    <>
      <div className={styles.head}>
        <ConnectionTile name={request.service ?? request.connection_name} size="lg" />
        <div>
          <Who account={request.requester} note={`${request.requester.id} asks to use ${request.can_decide ? "your " : ""}${request.connection_name}`} />
          <span className={styles.quiet}><Ago at={request.created_at} /></span>
        </div>
      </div>
      <blockquote className={styles.quote} style={{ margin: 0 }}>{request.reason}</blockquote>
      <Section title={deciding ? `What ${who} may do` : "Permissions"} text={deciding ? "Switch off what you do not want to allow." : undefined}>
        {deciding ? <PermissionSwitches items={lines(pending)} value={on} onChange={setOn} /> : (
          <Box>{lines(request.tools).map((line, index) => { const { status } = request.tools[index]!; return <Row key={line.id} title={line.name} note={line.description} end={<Badge tone={STATUS[status][1]}>{WORDS[status]}</Badge>} />; })}</Box>
        )}
      </Section>
      {deciding && (
        <div className={styles.form}>
          {missing && (
            <Notice title={again ? `Sign in to ${request.connection_name} again first` : `Connect ${request.connection_name} first`} action={<Button size="sm" loading={signIn.busy !== null} onClick={() => signIn.run("connect", own[0] ? signInAgain(own[0]) : connectService(request.service!))}>{again ? "Sign in again" : `Connect ${request.connection_name}`}</Button>}>
              {again ? "Its sign-in stopped working. Once you sign in again," : "Sign in once. After that,"} {who} gets only what is switched on here.
            </Notice>
          )}
          {signIn.note}
          {signIn.error && <Failure error={signIn.error} />}
          {usable.length > 1 && <Select label="Which account" value={picked || usable[0]!.id} onValueChange={setPicked} options={usable.map(item => ({ value: item.id, label: item.account?.label ? `${titleOf(item)}, ${item.account.label}` : titleOf(item) }))} />}
          <Input label="Note (optional)" value={note} onChange={event => setNote(event.target.value)} maxLength={1000} placeholder="Ask me before you send anything" />
          {decide.error && <Failure error={decide.error} />}
          <div className={styles.actions}>
            <Button loading={decide.isPending && decide.variables.allow} disabled={decide.isPending || missing || on.length === 0} onClick={() => decide.mutate({ allow: true })}>Allow</Button>
            <Button variant="secondary" loading={decide.isPending && !decide.variables.allow && !decide.variables.block} disabled={decide.isPending} onClick={() => decide.mutate({ allow: false })}>Don’t allow</Button>
            <ConfirmMorph label="Block" cancelLabel="Back" confirmLabel="Block" prompt={`Refuse this and everything ${who} asks later?`} onConfirm={() => decide.mutateAsync({ allow: false, block: true })} />
          </div>
          <p className={styles.quiet}>{who} gets a Ting with your answer. You can change it at any time.</p>
        </div>
      )}
      {!deciding && request.decided_by && (
        <Section title="Answer" action={request.can_decide || request.owner.uuid === me.data?.uuid ? request.connection_id && <ButtonLink size="xs" variant="soft" href={`/connections/${request.connection_id}/access`}>Change it</ButtonLink> : undefined}>
          <Box><Row title={<Who account={request.decided_by} />} note={request.note || undefined} end={<Ago at={request.updated_at} />} /></Box>
        </Section>
      )}
      {request.status === "pending" && !request.can_decide && (
        <Notice title="Waiting for an answer" action={request.requester.uuid === me.data?.uuid && <><CopyButton value={request.url} label="Copy the link for them" /><ConfirmMorph label="Cancel request" cancelLabel="Keep it" confirmLabel="Cancel it" onConfirm={() => cancel.mutateAsync()} /></>}>{nameOf(request.owner)} answers it on this page. You get a Ting when they do.</Notice>
      )}
    </>
  );
}

/** Tick boxes for a connection's tools. */
export function ToolChecks({ tools, value, onChange, skip = [] }: { tools: ToolSummary[]; value: string[]; onChange: (names: string[]) => void; skip?: string[] }) {
  return (
    <fieldset className={styles.fieldset}>
      <legend className={styles.legend}>Tools</legend>
      <div className={styles.checks}>
        {tools.map(tool => (
          <Checkbox
            key={tool.name}
            label={tool.name}
            description={skip.includes(tool.name) ? "You may use it already." : `${tool.read_only ? "Reads only. " : ""}${tool.description.length > 140 ? `${tool.description.slice(0, 139)}…` : tool.description}`}
            disabled={skip.includes(tool.name)}
            checked={value.includes(tool.name)}
            onCheckedChange={on => onChange(on === true ? [...value, tool.name] : value.filter(name => name !== tool.name))}
          />
        ))}
      </div>
    </fieldset>
  );
}

export function NewRequest() {
  const router = useRouter();
  const params = useSearchParams();
  const query = useQuery({ queryKey: ["requestable"], queryFn: connect.requestable });
  const [id, setId] = useState(params.get("connection") ?? "");
  const [tools, setTools] = useState<string[]>(params.getAll("tool"));
  const [reason, setReason] = useState("");
  const ask = useChange((names: string[]) => connect.ask({ connection: id, tools: names, reason: reason.trim() }), request => router.push(`/requests/${request.id}`), true);
  return (
    <Screen title="Ask for a permission" parent={{ label: "Requests", href: "/requests" }}>
      <Loaded query={query}>
        {items => {
          const connection = items.find(item => item.id === id);
          if (items.length === 0) return <EmptyState title="Nothing to ask for" description="Connections of your custodian, your Silicons’ custodian and your organizations show here when you may not use all of their tools yet." />;
          return (
            <form className={styles.form} onSubmit={event => { event.preventDefault(); ask.mutate(connection?.tools.length ? tools : ["*"]); }}>
              <Select label="Connection" placeholder="Choose one" value={connection ? id : ""} onValueChange={value => { setId(value); setTools([]); }} options={items.map(item => ({ value: item.id, label: `${item.name}, from ${nameOf(item.owner)}` }))} />
              {connection && (connection.tools.length > 0
                ? <ToolChecks tools={connection.tools} value={tools} onChange={setTools} skip={connection.allowed_tools ?? []} />
                : <Alert title="Its tools are not listed yet">You can ask for every tool. To pick single ones, wait until its owner has opened it once.</Alert>)}
              <Textarea label="Why" rows={3} value={reason} onChange={event => setReason(event.target.value)} required maxLength={1000} placeholder="To summarize customer mail every morning" description="Whoever decides reads this." />
              {ask.error && <Failure error={ask.error} />}
              <div className={styles.actions}><Button type="submit" loading={ask.isPending} disabled={!connection || !reason.trim() || (connection.tools.length > 0 && tools.length === 0)}>Send request</Button></div>
            </form>
          );
        }}
      </Loaded>
    </Screen>
  );
}
