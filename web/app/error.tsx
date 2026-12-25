"use client";

/** A page crashed while rendering: say so, keep the digest for a report, and offer to try again. */
import { useEffect } from "react";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import styles from "@/components/site/page.module.css";

export default function ErrorPage({ error, reset }: { error: Error & { digest?: string }; reset: () => void }) {
  useEffect(() => console.error(error), [error]);
  return (
    <main id="main" className={styles.lone}>
      <section className={styles.card} role="alert">
        <h1>This page stopped working</h1>
        <p>Something in the page failed{error.digest ? "" : `: ${error.message || "an unexpected error"}`}. Try again; if it keeps happening, quote the reference below when you report it.</p>
        {error.digest && <p><code>{error.digest}</code></p>}
        <div className={styles.stack}><Button onClick={reset}>Try again</Button><ButtonLink href="/" variant="ghost">Go to the home page</ButtonLink></div>
      </section>
    </main>
  );
}
