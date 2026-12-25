/** The frame of every public page after the landing page. */
import type { ReactNode } from "react";
import { getSession } from "@/lib/server/rsc";
import { SiteFooter } from "./footer";
import { SiteHeader } from "./header";
import styles from "./page.module.css";

export async function SitePage({ current, children }: { current?: string; children: ReactNode }) {
  return (
    <>
      <SiteHeader current={current} signedIn={(await getSession()) !== null} />
      <main id="main" tabIndex={-1} className={styles.main}>{children}</main>
      <SiteFooter />
    </>
  );
}
export function PageHead({ title, children }: { title: string; children: ReactNode }) {
  return <div className={styles.head}><h1>{title}</h1><p>{children}</p></div>;
}
