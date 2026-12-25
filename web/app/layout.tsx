/**
 * <html> and <body>: Silicon UI's look, Allo, and what every page's metadata shares. Public pages are server-rendered
 * with small islands; the workspace mounts its providers in app/(workspace)/layout.tsx.
 */
import "@teamofsilicons/silicon-ui/styles.css";
import "@/styles/global.css";
import type { Metadata, Viewport } from "next";
import localFont from "next/font/local";
import { headers } from "next/headers";
import type { ReactNode } from "react";
import { appConfig } from "@/lib/app.config";
import { publicOrigin } from "@/lib/server/site";

/** Allo by Josh Puckett (SIL OFL 1.1, assets/fonts/allo/OFL.txt), the family's face. */
const allo = localFont({ src: "../assets/fonts/allo/AlloVariable.woff2", weight: "100 900", variable: "--font-allo", display: "swap" });

export async function generateMetadata(): Promise<Metadata> {
  const origin = publicOrigin();
  const image = { url: `${origin}/og.png`, width: 1200, height: 630, alt: `${appConfig.name}: ${appConfig.tagline}` };
  return {
    metadataBase: new URL(origin),
    title: { default: appConfig.name, template: `%s · ${appConfig.name}` },
    description: appConfig.description,
    applicationName: appConfig.name,
    referrer: "strict-origin-when-cross-origin",
    // The workspace is private; each public page opens itself to search engines.
    robots: { index: false, follow: false },
    manifest: "/manifest.webmanifest",
    openGraph: { type: "website", siteName: appConfig.name, locale: "en_US", images: [image] },
    twitter: { card: "summary_large_image" },
  };
}

export const viewport: Viewport = { width: "device-width", initialScale: 1, viewportFit: "cover", themeColor: "#FFFFFF", colorScheme: "light" };

export default async function RootLayout({ children }: { children: ReactNode }) {
  const nonce = (await headers()).get("x-nonce") ?? undefined;
  return (
    <html lang="en" data-theme="light" className={allo.variable} suppressHydrationWarning>
      <head>
        {/* Marks a page with script before the first paint: only then does the landing text start unlit. */}
        <script nonce={nonce} dangerouslySetInnerHTML={{ __html: "document.documentElement.dataset.js=''" }} />
      </head>
      <body>{children}</body>
    </html>
  );
}
