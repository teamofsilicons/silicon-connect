/** /catalog/<id>: one public MCP: what it is, what connecting takes, and where it comes from. */
import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { ArrowLeft } from "lucide-react";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { ServiceTile } from "@/components/brand";
import { SitePage } from "@/components/site/page";
import { publicEntry, publicServices } from "@/lib/server/catalog";
import { safeLink } from "@/lib/format";
import { publicPage } from "@/lib/server/site";
import styles from "@/components/site/page.module.css";

async function load(params: Promise<{ entry: string }>) {
  const { entry: id } = await params;
  const { status, data } = await publicEntry(id);
  if (status === 404 || status === 400) notFound();
  if (!data) throw new Error("The catalog could not be reached.");
  return data;
}

export async function generateMetadata({ params }: PageProps<"/catalog/[entry]">): Promise<Metadata> {
  const entry = await load(params);
  return publicPage(`/catalog/${encodeURIComponent(entry.id)}`, entry.name, entry.description.slice(0, 200));
}

export default async function Page({ params }: PageProps<"/catalog/[entry]">) {
  const entry = await load(params);
  const source = safeLink(entry.source_url);
  const service = entry.featured ? (await publicServices()).data?.find(item => item.source_url === entry.source_url) : undefined;
  const template = entry.template;
  const local = template?.transport === "stdio";
  const steps = [
    local
      ? ["Register a computer", "This MCP runs on your own machine. The command line keeps it reachable while the machine is on."]
      : template?.auth_mode === "none"
        ? ["Add it", "It needs no account of its own, so it works right away."]
        : template
          ? ["Sign in with the provider", `Your ${entry.name} account is stored encrypted. No Silicon ever sees it.`]
          : ["Enter its address", "This listing has no ready setup. Its own page says where the server runs."],
    ["Choose who may use it", "Any Silicon can ask. You allow it or not, and decide what it may do."],
    ["Change your mind any time", "Remove a permission or the whole connection, and see every call that was made."],
  ];
  return (
    <SitePage current="/catalog">
      <div className={styles.entry}>
        <div>
          <div className={styles.entryHead}>
            <a className={styles.back} href="/catalog"><ArrowLeft size={14} aria-hidden style={{ display: "inline", verticalAlign: "-2px" }} /> Catalog</a>
            <ServiceTile name={entry.name} service={entry.featured ? entry.name : ""} size="lg" />
            <h1>{entry.name}</h1>
            <p>{entry.description || "No description."}</p>
            <ButtonLink href={service ? `/services/${encodeURIComponent(service.slug)}` : `/connections/new?entry=${encodeURIComponent(entry.id)}`}>Connect</ButtonLink>
          </div>
          <ol className={styles.steps}>{steps.map(([title, text]) => <li key={title}><strong>{title}</strong><p>{text}</p></li>)}</ol>
        </div>
        <dl className={styles.facts}>
          <div><dt>Listed as</dt><dd>{entry.featured ? <Badge tone="info">Official server</Badge> : entry.source === "public" ? <Badge tone="success">Reviewed release</Badge> : <Badge>Community</Badge>}</dd></div>
          {entry.owner && <div><dt>Published by</dt><dd>{entry.owner.display_name} ({entry.owner.id})</dd></div>}
          <div><dt>Category</dt><dd>{entry.category}</dd></div>
          {template && <div><dt>Runs</dt><dd>{local ? "On your computer" : "On the provider’s servers"}</dd></div>}
          {template?.url && <div><dt>Address</dt><dd><code>{template.url}</code></dd></div>}
          {source && <div><dt>Source</dt><dd><a href={source} rel="noopener noreferrer nofollow" target="_blank">{new URL(source).host}</a></dd></div>}
        </dl>
      </div>
    </SitePage>
  );
}
