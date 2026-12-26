"use client";
/** A service's own question before it runs a tool: what the call does, and the choices that the service offers. */
import { useParams } from "next/navigation";
import { useQuery } from "@tanstack/react-query";
import { Alert, type AlertTone } from "@teamofsilicons/silicon-ui/alert";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { connect, type Confirmation, type ConfirmationChoice } from "@/lib/connect";
import { Ago, ConnectionTile, Failure, Loaded, Row, Screen, Section, Who, nameOf, styles, useChange } from "./ui";

/** The open questions that this account can answer. */
export const useConfirmations = () => useQuery({ queryKey: ["confirmations"], queryFn: connect.confirmations, refetchInterval: 60_000 });

export const ConfirmationRow = ({ item }: { item: Confirmation }) => (
  <Row href={`/confirmations/${item.id}`} lead={<ConnectionTile name={item.service ?? item.connection_name} />} title={`${nameOf(item.caller)} wants to use ${item.tool} on ${item.connection_name}`} note={item.title} clamp end={<><Badge tone="warning">Confirm</Badge><Ago at={item.created_at} /></>} />
);

export function ConfirmationPage() {
  const { id } = useParams<{ id: string }>();
  // Another admin can answer it, the caller can cancel it, and an answer takes a moment to run.
  const query = useQuery({ queryKey: ["confirmations", id], queryFn: () => connect.confirmation(id), refetchInterval: ({ state }) => (state.data?.status === "running" ? 1_500 : state.data?.open ? 15_000 : false) });
  return (
    <Screen title="Confirmation" parent={{ label: "Requests", href: "/requests" }}>
      <Loaded query={query}>{item => <Question item={item} />}</Loaded>
    </Screen>
  );
}

/**
 * The service writes Markdown. Everything it could use to mislead, such as links and pictures, stays plain text.
 * shortcut: only **bold** and line breaks are drawn; use a safe Markdown renderer when a service sends lists or tables.
 */
const Words = ({ text }: { text: string }) => <blockquote className={styles.quote} style={{ margin: 0 }}>{text.split(/\*\*(.+?)\*\*/).map((part, index) => (index % 2 ? <strong key={index}>{part}</strong> : part))}</blockquote>;

const ENDED: Record<string, [string, AlertTone]> = { running: ["Your answer was sent. The tool is running.", "info"], completed: ["The tool ran.", "success"], tool_error: ["The tool ran and answered with an error.", "warning"] };

function Question({ item }: { item: Confirmation }) {
  const me = useQuery({ queryKey: ["me"], queryFn: connect.me });
  const answer = useChange((choice: ConfirmationChoice) => connect.confirm(item.id, choice.value), undefined, true);
  const always = item.choices.filter(choice => choice.effect === "always");
  const button = (choice: ConfirmationChoice) => (
    <Button key={choice.value} variant={choice.effect === "once" ? "primary" : "secondary"} loading={answer.isPending && answer.variables.value === choice.value} disabled={answer.isPending} onClick={() => answer.mutate(choice)}>{choice.label}</Button>
  );
  const [ended, tone] = ENDED[item.status] ?? [item.error?.message ?? "This question is closed.", item.error?.outcome_unknown ? "warning" : "info"];
  return (
    <>
      <div className={styles.head}>
        <ConnectionTile name={item.service ?? item.connection_name} size="lg" />
        <div>
          <Who account={item.caller} note={<>{item.caller.id} wants to use <code>{item.tool}</code> on {item.connection_name}</>} />
          <span className={styles.quiet}>{item.account.uuid !== item.caller.uuid && `Through the account of ${nameOf(item.account)}. `}Asked <Ago at={item.created_at} />.</span>
        </div>
      </div>
      {item.open ? (
        <>
          <Section title={item.title} text="The service asks this before it runs the tool. Nothing has happened yet.">
            {item.message && item.message !== item.title && <Words text={item.message} />}
          </Section>
          <Section title="What it sends" text="The exact input of the call.">
            <pre className={styles.pre} tabIndex={0}>{JSON.stringify(item.arguments ?? {}, null, 2)}</pre>
          </Section>
          {answer.error && <Failure error={answer.error} />}
          <div className={styles.actions}>{item.choices.filter(choice => choice.effect !== "always").map(button)}</div>
          {always.length > 0 && (
            <section className={styles.card} aria-label="Stop these questions">
              <div className={styles.sectionHead}><div><h2>Stop these questions</h2>{item.google ? (
                <p>
                  Google remembers this for up to 90 days, and may still ask about some important changes. It may cover every Silicon that uses this Google account through Silicon Connect, not only {nameOf(item.caller)}.
                  What you allow in Silicon Connect still applies: a Silicon can use only the tools you gave it.
                  To take it back, open <a href="https://studio.workspace.google.com/settings" target="_blank" rel="noopener noreferrer">Google Workspace Studio settings</a>, then Permissions, then the Non-Google tab.
                </p>
              ) : (
                <p>
                  The service remembers this. It may cover every Silicon that uses this account through Silicon Connect, not only {nameOf(item.caller)}.
                  What you allow in Silicon Connect still applies. You take it back in the service’s own settings.
                </p>
              )}</div></div>
              <div className={styles.actions}>{always.map(button)}</div>
            </section>
          )}
          <p className={styles.quiet}>Without an answer the question closes <Ago at={item.expires_at} /> and nothing is done.</p>
        </>
      ) : (
        <div className={styles.notice}>
          <Alert tone={tone} title={ended}>{item.answered_by && <>{nameOf(item.answered_by)} answered “{item.answer}”.</>}</Alert>
          {me.data?.uuid === item.caller.uuid && <div className={styles.actions}><ButtonLink size="sm" variant="secondary" href={`/activity/${item.id}`}>See the call</ButtonLink></div>}
        </div>
      )}
    </>
  );
}
