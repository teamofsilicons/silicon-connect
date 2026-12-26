"use client";
/** Activity: every call that you, your Silicons and people on your connections made. */
import { useParams } from "next/navigation";
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { Badge, type BadgeTone } from "@teamofsilicons/silicon-ui/badge";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { ConfirmMorph } from "@teamofsilicons/silicon-ui/confirm-morph";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import SegmentedControl from "@teamofsilicons/silicon-ui/segmented-control";
import { SearchField } from "@teamofsilicons/silicon-ui/search-field";
import { connect, type Call } from "@/lib/connect";
import { McpResult } from "./result";
import { Ago, Box, ConnectionTile, Loaded, Notice, Row, Screen, Section, Who, nameOf, styles, useChange } from "./ui";

const LABEL: Record<string, [string, BadgeTone]> = { completed: ["Done", "success"], tool_error: ["Tool error", "danger"], failed: ["Failed", "danger"], unknown: ["Outcome unknown", "warning"], cancelled: ["Cancelled", "neutral"], running: ["Running", "info"], queued: ["Waiting", "info"], awaiting_confirmation: ["Waiting for a confirmation", "warning"] };
const CallBadge = ({ status }: { status: string }) => { const [label, tone] = LABEL[status] ?? [status, "neutral"]; return <Badge tone={tone}>{label}</Badge>; };
const METHODS: Record<string, string> = { "tools/list": "Listed the tools", "resources/list": "Listed the resources", "resources/read": "Read a resource", "prompts/list": "Listed the prompts", "prompts/get": "Read a prompt" };
const did = (call: Call) => (call.tool_name ? <code>{call.tool_name}</code> : METHODS[call.method] ?? call.method);
const active = (call: Call) => ["running", "queued", "awaiting_confirmation"].includes(call.status);

export function Activities() {
  const query = useQuery({ queryKey: ["calls"], queryFn: connect.calls, refetchInterval: 20_000 });
  const [search, setSearch] = useState("");
  const [show, setShow] = useState("tools");
  return (
    <Screen title="Activity">
      <Loaded query={query}>
        {calls => {
          const word = search.trim().toLowerCase();
          const found = calls.filter(call => (show === "all" || call.tool_name) && `${call.connection_name} ${call.tool_name ?? call.method} ${call.caller.id} ${call.caller.display_name} ${call.status}`.toLowerCase().includes(word));
          return calls.length === 0 ? <EmptyState title="No calls yet" description="Each call that you or your Silicons make shows here, with its answer." /> : (
            <>
              <div className={styles.actions}><SegmentedControl label="Show" value={show} onValueChange={setShow} options={[{ value: "tools", label: "Tool calls" }, { value: "all", label: "Everything" }]} /></div>
              <SearchField label="Search calls" hideLabel placeholder="Search by tool, connection or who called" value={search} onValueChange={setSearch} />
              {found.length > 0 ? <Box>{found.slice(0, 200).map(call => <Row key={call.id} href={`/activity/${call.id}`} lead={<ConnectionTile name={call.connection_name} />} title={did(call)} note={`${nameOf(call.caller)} on ${call.connection_name}`} end={<><CallBadge status={call.status} /><Ago at={call.created_at} /></>} />)}</Box> : <p className={styles.quiet}>{word ? `No call matches “${search}”.` : "No tool was used yet. Everything also shows when tools were listed."}</p>}
            </>
          );
        }}
      </Loaded>
    </Screen>
  );
}

export function CallPage() {
  const { id } = useParams<{ id: string }>();
  const query = useQuery({ queryKey: ["calls", id], queryFn: () => connect.callDetail(id), refetchInterval: ({ state }) => (state.data && active(state.data) ? 2_000 : false) });
  const cancel = useChange(() => connect.cancelCall(id));
  return (
    <Screen title="Call" parent={{ label: "Activity", href: "/activity" }} actions={query.data && <CallBadge status={query.data.status} />}>
      <Loaded query={query}>
        {call => (
          <>
            <dl className={styles.facts}>
              <div><dt>What</dt><dd>{did(call)}</dd></div>
              <div><dt>Connection</dt><dd><a href={`/connections/${call.connection_id}`}>{call.connection_name}</a></dd></div>
              <div><dt>Called by</dt><dd><Who account={call.caller} /></dd></div>
              {call.execution_account && <div><dt>Through the account of</dt><dd><Who account={call.execution_account} /></dd></div>}
              <div><dt>Started</dt><dd><Ago at={call.created_at} /></dd></div>
              {call.completed_at && <div><dt>Took</dt><dd>{Math.max(1, call.completed_at - call.created_at)} s</dd></div>}
            </dl>
            {call.status === "awaiting_confirmation" && <Notice title="The service wants a confirmation first" action={<ButtonLink size="sm" href={`/confirmations/${call.id}`}>Open the question</ButtonLink>}>Nothing has happened yet. Whoever the provider account belongs to answers it.</Notice>}
            {active(call) && <div className={styles.actions}><ConfirmMorph label="Cancel call" cancelLabel="Let it run" confirmLabel="Cancel it" onConfirm={() => cancel.mutateAsync()} /></div>}
            {call.error && <Alert tone={call.error.outcome_unknown ? "warning" : "danger"} title={call.error.message}>{call.error.outcome_unknown && "It may have completed. Check with the provider before you try again. "}{call.error.recovery}</Alert>}
            {call.result_expired && <Alert title="The answer was erased">We keep what a call sent and its answer for 30 days, and only while the connection exists and its account stays connected. To read it again, make a new call.</Alert>}
            {call.result && <Section title="Answer"><McpResult result={call.result} callId={call.id} /></Section>}
          </>
        )}
      </Loaded>
    </Screen>
  );
}
