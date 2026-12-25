import { LOGOS } from "@/lib/logos";
import { appConfig } from "@/lib/app.config";
import styles from "./brand.module.css";

/** The family's square and circle, joined. */
export function ConnectMark({ className }: { className?: string }) {
  return (
    <svg className={className} viewBox="0 0 28 11" fill="currentColor" aria-hidden="true" focusable="false">
      <rect width="11" height="11" rx="1.6" />
      <rect x="10" y="4" width="8" height="3" />
      <circle cx="22.5" cy="5.5" r="5.5" />
    </svg>
  );
}

export function Wordmark() {
  return (
    <span className={styles.wordmark}>
      <ConnectMark className={styles.mark} />
      <span>{appConfig.name}</span>
    </span>
  );
}

/** A service's mark in its own colour on a white tile, or its first letter when we have no licensed mark. */
export function ServiceTile({ name, service, size = "md" }: { name: string; service?: string | null; size?: "sm" | "md" | "lg" }) {
  const logo = LOGOS[service ?? name];
  return (
    <span className={styles.tile} data-size={size} aria-hidden="true">
      {logo ? <svg viewBox="0 0 24 24" fill={logo[0]}><path d={logo[1]} /></svg> : (name.match(/[\p{L}\p{N}]/u)?.[0] ?? "?").toUpperCase()}
    </span>
  );
}
