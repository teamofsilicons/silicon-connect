"use client";
/** The public pages' header: the mark, one centred pill of links, and the account actions. */
import { useState } from "react";
import { ArrowUpRight, Menu } from "lucide-react";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { NavItem, NavList } from "@teamofsilicons/silicon-ui/nav-list";
import { Popover, PopoverContent, PopoverTrigger } from "@teamofsilicons/silicon-ui/popover";
import { Wordmark } from "@/components/brand";
import { appConfig } from "@/lib/app.config";
import { GitHubMark } from "./icons";
import styles from "./header.module.css";

const links = [
  { label: "Services", href: "/catalog" },
  { label: "Organizations", href: "/#organizations" },
  { label: "Docs", href: "/docs" },
];

function Actions({ signedIn, className }: { signedIn: boolean; className?: string }) {
  return (
    <div className={className}>
      {signedIn ? (
        <ButtonLink size="sm" href={appConfig.home}>Open Connect</ButtonLink>
      ) : (
        <>
          <ButtonLink size="sm" href="/auth/sign-in?intent=signup">Get started</ButtonLink>
          <ButtonLink size="sm" variant="secondary" href="/auth/sign-in">Log in</ButtonLink>
        </>
      )}
    </div>
  );
}

export function SiteHeader({ current, signedIn = false }: { current?: string; signedIn?: boolean }) {
  const [open, setOpen] = useState(false);
  const github = { href: appConfig.links.source, target: "_blank", rel: "noopener noreferrer" };
  return (
    <>
      <a className="skip-link" href="#main">Skip to content</a>
      <header className={styles.header}>
        <nav className={styles.bar} aria-label={appConfig.name}>
          <a className={styles.home} href="/" aria-label={`${appConfig.name}, home`}><Wordmark /></a>
          <div className={styles.center}>
            <div className={styles.group}>
              {links.map(link => (
                <a key={link.href} href={link.href} className={styles.item} aria-current={current === link.href ? "page" : undefined}>{link.label}</a>
              ))}
            </div>
            <div className={styles.group}>
              <a {...github} className={styles.item} data-icon aria-label="Source on GitHub (opens in a new tab)"><GitHubMark /></a>
            </div>
          </div>
          <Actions signedIn={signedIn} className={styles.actions} />
          <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger className={styles.toggle} aria-label="Menu"><Menu aria-hidden size={20} /></PopoverTrigger>
            <PopoverContent align="end" aria-label="Menu">
              <Actions signedIn={signedIn} className={styles.menuActions} />
              <NavList label="Pages" onNavigate={() => setOpen(false)}>
                {links.map(link => <NavItem key={link.href} href={link.href} active={current === link.href}>{link.label}</NavItem>)}
              </NavList>
              <ButtonLink {...github} size="sm" variant="ghost"><GitHubMark /> GitHub <ArrowUpRight size={14} aria-hidden /></ButtonLink>
            </PopoverContent>
          </Popover>
        </nav>
      </header>
    </>
  );
}
