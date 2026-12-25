/** /catalog: every public MCP. No sign-in. */
import type { Metadata } from "next";
import { Alert } from "@teamofsilicons/silicon-ui/alert";
import { CatalogBrowser } from "@/components/catalog";
import { catalogItem } from "@/lib/catalog-item";
import { PageHead, SitePage } from "@/components/site/page";
import { publicCatalog } from "@/lib/server/catalog";
import { publicPage } from "@/lib/server/site";

export async function generateMetadata(): Promise<Metadata> {
  return publicPage("/catalog", "Catalog", "MCP servers for GitHub, Gmail, Notion, Linear and hundreds more. Connect one, then decide which Carbons and Silicons may use it.");
}

export default async function Page() {
  const { data } = await publicCatalog();
  return (
    <SitePage current="/catalog">
      <PageHead title="Catalog">Pick a service, connect your account, then decide who may use it. Missing one? <a href="/docs#publish">Add your own MCP</a>.</PageHead>
      {data ? <CatalogBrowser entries={data.map(catalogItem)} base="/catalog/" /> : (
        <Alert tone="warning" title="The catalog could not be loaded">
          The service did not answer. Nothing is wrong on your side; <a href="/catalog">load the page again</a> in a moment.
        </Alert>
      )}
    </SitePage>
  );
}
