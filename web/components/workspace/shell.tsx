"use client";
/** The signed-in frame: the sidebar, ⌘K, the account menu, toasts and the session keeper. */
import Link from "next/link";
import { usePathname, useRouter } from "next/navigation";
import { useEffect, useState, type ReactNode } from "react";
import { QueryClientProvider, useQuery } from "@tanstack/react-query";
import { ArrowUpRight, BookOpen, CircleUserRound, LogOut, Plus } from "lucide-react";
import { AccountMenu, AccountMenuItem, AccountMenuSeparator } from "@teamofsilicons/silicon-ui/account-menu";
import { AppShell } from "@teamofsilicons/silicon-ui/app-shell";
import { NavItem, NavList, NavSection } from "@teamofsilicons/silicon-ui/nav-list";
import { SiliconProvider, type SiliconLinkProps } from "@teamofsilicons/silicon-ui/provider";
import { ToastStack, ToastStackProvider, useToastStack } from "@teamofsilicons/silicon-ui/toast-stack";
import { ConnectMark, Wordmark } from "@/components/brand";
import type { SessionView } from "@/lib/account";
import { appConfig, sectionFor } from "@/lib/app.config";
import { connect } from "@/lib/connect";
import { createQueryClient } from "@/lib/client/query";
import { startSessionKeeper, useSignOut } from "@/lib/client/session";
import { kindNoun } from "@/lib/format";
import { connectToasts, notifyError } from "@/lib/notify";
import { useConfirmations } from "./confirmations";
import styles from "./workspace.module.css";

/** Addresses the server answers itself, and other sites, load whole. */
const AppLink = ({ href, ...rest }: SiliconLinkProps) =>
  sectionFor(href.split(/[?#]/)[0]!) ? <Link href={href} {...rest} /> : <a href={href} {...rest} />;

function Toasts() {
  const stack = useToastStack();
  useEffect(() => connectToasts(stack), [stack]);
  return <ToastStack />;
}

function Frame({ session, accountsUrl, children }: { session: SessionView; accountsUrl: string; children: ReactNode }) {
  const pathname = usePathname();
  const router = useRouter();
  const { signOut } = useSignOut();
  const me = useQuery({ queryKey: ["me"], queryFn: connect.me });
  const requests = useQuery({ queryKey: ["requests"], queryFn: connect.requests, refetchInterval: 60_000 });
  const confirmations = useConfirmations();
  const waiting = (requests.data?.filter(request => request.can_decide && request.status === "pending").length ?? 0) + (confirmations.data?.length ?? 0);
  const account = session.account!;
  const items = appConfig.nav.filter(item => !item.admin || me.data?.admin);
  const row = (item: (typeof items)[number]) => (
    <NavItem key={item.href} href={item.href} icon={<item.icon />} active={sectionFor(pathname) === item} trailing={item.href === "/requests" && waiting > 0 ? <span className={styles.count} aria-label={`${waiting} waiting`}>{waiting}</span> : undefined}>{item.label}</NavItem>
  );
  return (
    <AppShell
      brand={<Link className={styles.brand} href={appConfig.home} aria-label={appConfig.name}><Wordmark /></Link>}
      brandMark={<Link className={styles.brand} href={appConfig.home} aria-label={appConfig.name}><ConnectMark /></Link>}
      storageKey={`${appConfig.appId}:sidebar`}
      rail
      nav={<NavList label="Main">{items.filter(item => !item.build).map(row)}<NavSection label="Manage">{items.filter(item => item.build).map(row)}<NavItem href="/docs" icon={<BookOpen />}>Docs</NavItem></NavSection></NavList>}
      account={place => (
        <AccountMenu name={account.display_name || account.id} avatarSrc={account.pfp_url ?? undefined} detail={`${account.id} · ${kindNoun(account.kind)}`} presentation={place === "menu" ? "list" : "menu"}>
          <AccountMenuItem href={accountsUrl} target="_blank" rel="noopener noreferrer" icon={<CircleUserRound size={16} />} trailing={<ArrowUpRight size={14} />}>Your account</AccountMenuItem>
          <AccountMenuItem href={`/auth/sign-in?prompt=select_account&return_to=${encodeURIComponent(pathname)}`} icon={<Plus size={16} />}>Use another account</AccountMenuItem>
          <AccountMenuSeparator />
          <AccountMenuItem icon={<LogOut size={16} />} onClick={() => void signOut().catch(error => notifyError(error, "Could not sign out"))}>Sign out</AccountMenuItem>
        </AccountMenu>
      )}
      commands={[
        ...items.map(item => ({ id: item.href, label: item.label, group: "Go to", keywords: item.keywords, icon: <item.icon size={16} /> })),
        { id: "/mine/new", label: "Add an MCP by address", group: "Do", keywords: ["custom", "url", "publish"], icon: <Plus size={16} /> },
        { id: "/requests/new", label: "Ask for a permission", group: "Do", keywords: ["request", "access"], icon: <Plus size={16} /> },
      ]}
      onCommand={item => router.push(item.id)}
      commandsPlaceholder="Where to?"
    >
      {children}
    </AppShell>
  );
}

export function Workspace({ session, accountsUrl, children }: { session: SessionView; accountsUrl: string; children: ReactNode }) {
  const [client] = useState(createQueryClient);
  useEffect(() => startSessionKeeper(session), [session]);
  return (
    <QueryClientProvider client={client}>
      <SiliconProvider link={AppLink}>
        <ToastStackProvider>
          <Frame session={session} accountsUrl={accountsUrl}>{children}</Frame>
          <Toasts />
        </ToastStackProvider>
      </SiliconProvider>
    </QueryClientProvider>
  );
}
