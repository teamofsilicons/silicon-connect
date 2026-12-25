"use client";
/** Permission requests: answering them, and asking. */
import { useParams, useRouter, useSearchParams } from "next/navigation";
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Check, X } from "lucide-react";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Badge, type BadgeTone } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { Checkbox } from "@teamofsilicons/silicon-ui/checkbox";
import { ConfirmMorph } from "@teamofsilicons/silicon-ui/confirm-morph";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import { Input } from "@teamofsilicons/silicon-ui/input";
import { Select } from "@teamofsilicons/silicon-ui/select";
import { Textarea } from "@teamofsilicons/silicon-ui/textarea";
import { connect, type PermissionRequest, type RequestedTool, type ToolSummary } from "@/lib/connect";
import { plural } from "@/lib/format";
import { Ago, Box, ConnectionTile, Failure, Loaded, Notice, Row, Screen, Section, Who, nameOf, styles, useChange } from "./ui";

const STATUS: Record<PermissionRequest["status"], [string, BadgeTone]> = {
  pending: ["Waiting", "warning"], approved: ["Approved", "success"], partly_approved: ["Partly approved", "info"], rejected: ["Rejected", "neutral"], cancelled: ["Cancelled", "neutral"],
};
const StatusChip = ({ status }: { status: PermissionRequest["status"] }) => <Badge tone={STATUS[status][1]}>{STATUS[status][0]}</Badge>;
const wants = (tools: RequestedTool[]) => (tools.some(tool => tool.tool === "*") ? "every tool" : plural(tools.length, "tool"));

export function Requests() {
  const query = useQuery({ queryKey: ["requests"], queryFn: connect.requests, refetchInterval: 60_000 });
  return (
    <Screen title="Requests" actions={<ButtonLink size="sm" variant="secondary" href="/requests/new">Ask for a permission</ButtonLink>}>
      <Loaded query={query}>
        {items => {
          const row = (item: PermissionRequest) => (
            <Row key={item.id} href={`/requests/${item.id}`} lead={<ConnectionTile name={item.connection_name} />} title={`${nameOf(item.requester)} asks to use ${wants(item.tools)} of ${item.connection_name}`} note={item.reason} clamp end={<><StatusChip status={item.status} /><Ago at={item.updated_at} /></>} />
          );
          const waiting = items.filter(item => item.status === "pending" && item.can_decide);
          const rest = items.filter(item => !waiting.includes(item));
          return (
            <>
              <Section title="Waiting for your answer">
                {waiting.length > 0 ? <Box>{waiting.map(row)}</Box> : <EmptyState title="Nothing to answer" description="When a Silicon or Carbon asks to use one of your connections, it shows here and a Ting tells you." />}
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

function Answer({ request }: { request: PermissionRequest }) {
  const me = useQuery({ queryKey: ["me"], queryFn: connect.me });
  const [answers, setAnswers] = useState<Record<string, boolean>>({});
  const [note, setNote] = useState("");
  const pending = request.tools.filter(tool => tool.status === "pending");
  const deciding = request.status === "pending" && request.can_decide;
  const decide = useChange((decisions: Record<string, boolean>) => connect.decide(request.id, decisions, note.trim()), "Answer sent", true);
  const cancel = useChange(() => connect.cancelRequest(request.id), "Request cancelled");
  const chosen = Object.keys(answers).length;
  const all = (approve: boolean) => decide.mutate(Object.fromEntries(pending.map(tool => [tool.tool, approve])));
  return (
    <>
      <div className={styles.head}>
        <ConnectionTile name={request.connection_name} size="lg" />
        <div>
          <Who account={request.requester} note={`${request.requester.id} asks to use ${wants(request.tools)} of ${request.connection_name}`} />
          <span className={styles.quiet}><Ago at={request.created_at} />{request.can_decide && <>. <a href={`/connections/${request.connection_id}/access`}>See who can use it now</a></>}</span>
        </div>
      </div>
      <blockquote className={styles.quote} style={{ margin: 0 }}>{request.reason}</blockquote>
      <Section title="Tools" text={deciding ? "Answer each one. What you leave open keeps waiting." : undefined}>
        <Box>
          {request.tools.map(tool => (
            <Row
              key={tool.tool}
              title={<>{tool.tool === "*" ? "Every tool, now and later" : <code>{tool.tool}</code>}{tool.read_only && <Badge size="sm">Reads only</Badge>}</>}
              note={tool.tool === "*" ? "Includes tools that change or delete things. Asking for single tools is safer." : tool.description}
              end={deciding && tool.status === "pending" ? (
                <span role="group" aria-label={`Answer for ${tool.tool}`} className={styles.actions}>
                  <Button size="sm" variant={answers[tool.tool] === false ? "danger" : "secondary"} aria-pressed={answers[tool.tool] === false} onClick={() => setAnswers({ ...answers, [tool.tool]: false })}><X size={14} aria-hidden /> Reject</Button>
                  <Button size="sm" variant={answers[tool.tool] ? "primary" : "secondary"} aria-pressed={answers[tool.tool] === true} onClick={() => setAnswers({ ...answers, [tool.tool]: true })}><Check size={14} aria-hidden /> Approve</Button>
                </span>
              ) : <Badge tone={STATUS[tool.status][1]}>{STATUS[tool.status][0]}</Badge>}
            />
          ))}
        </Box>
      </Section>
      {deciding && (
        <div className={styles.form}>
          <Input label="Note (optional)" value={note} onChange={event => setNote(event.target.value)} maxLength={1000} placeholder="Ask me before you send anything" />
          {decide.error && <Failure error={decide.error} />}
          <div className={styles.actions}>
            {chosen > 0 ? <Button loading={decide.isPending} onClick={() => decide.mutate(answers)}>{chosen === pending.length ? "Send answer" : `Send ${plural(chosen, "answer")}`}</Button> : (
              <>
                <Button loading={decide.isPending} onClick={() => all(true)}>Approve all</Button>
                <Button variant="secondary" disabled={decide.isPending} onClick={() => all(false)}>Reject all</Button>
              </>
            )}
          </div>
          <p className={styles.quiet}>{nameOf(request.requester)} gets a Ting with your answer. You can change it later under Permissions.</p>
        </div>
      )}
      {!deciding && request.decided_by && <Section title="Answer"><Box><Row title={<Who account={request.decided_by} />} note={request.note || undefined} end={<Ago at={request.updated_at} />} /></Box></Section>}
      {request.status === "pending" && !request.can_decide && (
        <Notice title="Waiting for an answer" action={request.requester.uuid === me.data?.uuid && <ConfirmMorph label="Cancel request" cancelLabel="Keep it" confirmLabel="Cancel it" onConfirm={() => cancel.mutateAsync()} />}>{nameOf(request.owner)} was told with a Ting. You get one when they answer.</Notice>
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
