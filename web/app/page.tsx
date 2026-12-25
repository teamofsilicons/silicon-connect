/** /: the landing page. A signed-in browser goes on to its connections instead (proxy.ts). */
import type { Metadata } from "next";
import { headers } from "next/headers";
import { SiteFooter } from "@/components/site/footer";
import { SiteHeader } from "@/components/site/header";
import { Landing } from "@/components/site/landing";
import { appConfig } from "@/lib/app.config";
import { getSession } from "@/lib/server/rsc";
import { publicPage, publicOrigin } from "@/lib/server/site";

export async function generateMetadata(): Promise<Metadata> {
  return publicPage("/", `${appConfig.name}: ${appConfig.tagline.replace(/\.$/, "")}`, appConfig.description);
}

export default async function Page() {
  const [session, requestHeaders] = await Promise.all([getSession(), headers()]);
  const graph = {
    "@context": "https://schema.org",
    "@type": "SoftwareApplication",
    name: appConfig.name,
    description: appConfig.description,
    url: `${publicOrigin()}/`,
    applicationCategory: "BusinessApplication",
    operatingSystem: "Web, Linux, Windows, macOS",
    installUrl: appConfig.links.store,
    softwareHelp: `${publicOrigin()}/docs`,
  };
  return (
    <>
      <SiteHeader signedIn={session !== null} />
      <main id="main" tabIndex={-1}><Landing signedIn={session !== null} /></main>
      <SiteFooter />
      <script type="application/ld+json" nonce={requestHeaders.get("x-nonce") ?? undefined} dangerouslySetInnerHTML={{ __html: JSON.stringify(graph).replace(/</g, "\\u003c") }} />
    </>
  );
}
