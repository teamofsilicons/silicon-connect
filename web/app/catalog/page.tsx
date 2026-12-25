/** /catalog: every service, and every MCP that others published. No sign-in. */
import type { Metadata } from "next";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { CatalogBrowser } from "@/components/catalog";
import { catalogItem, serviceItem } from "@/lib/catalog-item";
import { PageHead, SitePage } from "@/components/site/page";
import { publicCatalog, publicServices } from "@/lib/server/catalog";
import { publicPage } from "@/lib/server/site";

export async function generateMetadata(): Promise<Metadata> {
  return publicPage("/catalog", "Catalog", "Gmail, Notion, GitHub, Linear and many more. Connect one with one press, then decide which Silicons may use it.");
}

export default async function Page() {
  const [{ data: services }, { data }] = await Promise.all([publicServices(), publicCatalog()]);
  return (
    <SitePage current="/catalog">
      <PageHead title="Catalog">Pick a service and sign in. Then decide which Silicons may use it. Missing one? <a href="/connections">Ask for it</a>, and hear from us when it is ready.</PageHead>
      {data && services ? <CatalogBrowser entries={[...services.map(serviceItem), ...data.filter(entry => !entry.featured).map(catalogItem)]} base="/catalog/" /> : (
        <Alert tone="warning" title="The catalog could not be loaded">
          The service did not answer. Nothing is wrong on your side; <a href="/catalog">load the page again</a> in a moment.
        </Alert>
      )}
    </SitePage>
  );
}
