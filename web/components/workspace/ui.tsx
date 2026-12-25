"use client";
/** The workspace's page, section and row, and the three states every list has: loading, failed and empty. */
import { useEffect, useState, type ReactNode } from "react";
import { useMutation, useQueryClient, type UseQueryResult } from "@tanstack/react-query";
import { Building2, Users } from "lucide-react";
import { Alert, type AlertTone } from "@teamofsilicons/silicon-ui/alert";
import { Avatar } from "@teamofsilicons/silicon-ui/avatar";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { PageBar } from "@teamofsilicons/silicon-ui/page-bar";
import { SiliconLink } from "@teamofsilicons/silicon-ui/provider";
import { Skeleton } from "@teamofsilicons/silicon-ui/skeleton";
import { ServiceTile } from "@/components/brand";
import { connectionName, type AccountRef } from "@/lib/connect";
import type { ApiError } from "@/lib/errors";
import { formatDateTime, formatRelative } from "@/lib/format";
import { LOGOS } from "@/lib/logos";
import { notify } from "@/lib/notify";
import styles from "./workspace.module.css";

export { styles };

export function Screen({ title, parent, actions, children }: { title: string; parent?: { label: string; href: string }; actions?: ReactNode; children: ReactNode }) {
  useEffect(() => { document.title = `${title} · Silicon Connect`; }, [title]);
  return <><PageBar title={title} parent={parent} actions={actions} /><div className={styles.body}>{children}</div></>;
}

export function Section({ title, text, action, children }: { title: string; text?: ReactNode; action?: ReactNode; children?: ReactNode }) {
  return (
    <section className={styles.section} aria-label={title}>
      <div className={styles.sectionHead}><div><h2>{title}</h2>{text && <p>{text}</p>}</div>{action}</div>
      {children}
    </section>
  );
}

export const Box = ({ children }: { children: ReactNode }) => <ul className={styles.box}>{children}</ul>;

export function Row({ href, lead, title, note, end, clamp }: { href?: string; lead?: ReactNode; title: ReactNode; note?: ReactNode; end?: ReactNode; clamp?: boolean }) {
  const inside = (
    <>
      {lead}
      <span className={styles.rowText}><span className={styles.rowTitle}>{title}</span>{note && <span className={`${styles.rowNote} ${clamp ? styles.clamp : ""}`}>{note}</span>}</span>
      {end && <span className={styles.rowEnd}>{end}</span>}
    </>
  );
  return <li>{href ? <SiliconLink className={styles.row} href={href}>{inside}</SiliconLink> : <div className={styles.row}>{inside}</div>}</li>;
}

/** An alert with what to do about it below: an Alert itself holds only running text. */
export function Notice({ title, tone, children, action }: { title: string; tone?: AlertTone; children?: ReactNode; action?: ReactNode }) {
  return <div className={styles.notice}><Alert title={title} tone={tone}>{children}</Alert>{action && <div className={styles.actions}>{action}</div>}</div>;
}

export function Failure({ error, retry }: { error: ApiError; retry?: () => void }) {
  return <Notice tone="danger" title={error.message} action={retry && <Button variant="secondary" size="sm" onClick={retry}>Try again</Button>}>{error.hint}</Notice>;
}

/** What a query found, or why there is nothing yet. */
export function Loaded<T>({ query, children }: { query: UseQueryResult<T, ApiError>; children: (data: T) => ReactNode }) {
  if (query.data !== undefined) return children(query.data);
  if (query.error) return <Failure error={query.error} retry={() => void query.refetch()} />;
  return <Skeleton label="Loading" lines={4} />;
}

/** A change, then everything on screen read again. Failures toast unless `inline`, where the form shows them. */
export function useChange<V = void, R = unknown>(run: (value: V) => Promise<R>, done?: string | ((result: R, value: V) => void), inline = false) {
  const client = useQueryClient();
  return useMutation<R, ApiError, V>({
    mutationFn: run,
    meta: { toast: !inline },
    onSuccess: async (result, value) => {
      if (typeof done === "string") notify.success(done);
      // A tool list is a call to the provider: it is read again only on request.
      await client.invalidateQueries({ predicate: query => query.queryKey[0] !== "tools" });
      if (typeof done === "function") done(result, value);
    },
  });
}

export const kindOf = (account: AccountRef) => ({ silicon: "Silicon", team: "Team", organization: "Organization" })[account.kind] ?? "Carbon";
export const nameOf = (account: AccountRef) => account.display_name || account.id || account.uuid;

/** Who an answer names: a Carbon, a Silicon, a team or an organization. */
export function Who({ account, note }: { account: AccountRef; note?: ReactNode }) {
  const group = account.kind === "team" || account.kind === "organization";
  const photo = account.pfp_url?.startsWith("/api/") ? `/api${account.pfp_url}` : account.pfp_url;
  return (
    <span className={styles.who}>
      {group ? <span className={styles.group} aria-hidden="true">{account.kind === "team" ? <Users size={16} /> : <Building2 size={16} />}</span> : <Avatar name={nameOf(account)} src={photo ?? undefined} size="sm" />}
      <span><strong>{nameOf(account)}</strong><small>{note ?? (group ? kindOf(account) : account.id || kindOf(account))}</small></span>
    </span>
  );
}

/** Times arrive in seconds. */
export function Ago({ at }: { at: number | null | undefined }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => { const timer = setInterval(() => setNow(Date.now()), 60_000); return () => clearInterval(timer); }, []);
  if (!at) return <>Never</>;
  return <time dateTime={new Date(at * 1000).toISOString()} title={formatDateTime(at * 1000)}>{formatRelative(at * 1000, now)}</time>;
}

/** The service a connection seems to be for, from its name: only decides which mark to draw. */
const services = Object.keys(LOGOS).map(name => [connectionName(name), name] as const).sort(([a], [b]) => b.length - a.length);
export const ConnectionTile = ({ name, size }: { name: string; size?: "sm" | "md" | "lg" }) => {
  const plain = connectionName(name);
  return <ServiceTile name={name} service={services.find(([key]) => plain === key || plain.startsWith(`${key}-`))?.[1] ?? ""} size={size} />;
};
