/**
 * This site's public addresses for metadata and the public files (robots.txt, the sitemap, llms.txt, the social image).
 * They never throw: a server without its environment still answers its public files (the boot check and proxy.ts
 * report the missing settings), with this machine's address in place of SILICON_CONNECT_URL.
 */
import type { Metadata } from "next";
import { appConfig } from "../app.config";
import { ACCOUNTS } from "../endpoints";
import { accountsPages } from "./accounts";
import { serverEnv } from "./env";

export function publicOrigin(): string {
  try {
    return serverEnv().publicUrl;
  } catch {
    return `http://localhost:${process.env.PORT || "4260"}`;
  }
}

/** Silicon Accounts' public origin (where a Carbon manages their account). */
export async function accountsOrigin(): Promise<string> {
  try {
    return (await accountsPages())?.origin ?? serverEnv().accountsBackendUrl;
  } catch {
    return ACCOUNTS;
  }
}

/** What every public page tells search engines and link previews. */
export function publicPage(path: string, title: string, description: string): Metadata {
  const origin = publicOrigin();
  const url = `${origin}${path}`;
  const full = path === "/" ? title : `${title} · ${appConfig.name}`;
  const image = { url: `${origin}/og.png`, width: 1200, height: 630, alt: `${appConfig.name}: ${appConfig.tagline}` };
  return {
    title: { absolute: full },
    description,
    alternates: { canonical: url },
    robots: { index: true, follow: true },
    openGraph: { type: "website", url, title: full, description, siteName: appConfig.name, images: [image] },
    twitter: { card: "summary_large_image", title: full, description, images: [image.url] },
  };
}
