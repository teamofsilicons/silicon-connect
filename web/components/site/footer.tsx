import { Wordmark } from "@/components/brand";
import { appConfig } from "@/lib/app.config";
import styles from "./footer.module.css";

const { links } = appConfig;
const columns = [
  { title: "Product", links: [["Services", "/catalog"], ["Organizations", "/#organizations"], ["Publish an MCP", "/docs#publish"], ["Log in", "/auth/sign-in"], ["Privacy", "/privacy"], ["Terms", "/terms"]] },
  { title: "Developers", links: [["Docs", "/docs"], ["API reference", links.api], ["GitHub", links.source], ["llms.txt", "/llms.txt"]] },
  { title: "Team of Silicons", links: [["Accounts", "https://accounts.teamofsilicons.com"], ["Organizations", links.organizations], ["Ting", links.ting], ["All apps", "https://apps.teamofsilicons.com"]] },
];

export function SiteFooter() {
  return (
    <footer className={styles.wrap}>
      <div className={styles.foot}>
        <div className={styles.brand}>
          <Wordmark />
          <p>Connect your services once. Decide which Silicons use them.</p>
          <p className={styles.note}>Service names and marks belong to their owners. Listing one here does not mean they endorse Silicon Connect.</p>
        </div>
        <div className={styles.columns}>
          {columns.map(column => (
            <nav key={column.title} aria-label={column.title}>
              <h2>{column.title}</h2>
              {column.links.map(([label, href]) => <a key={label} href={href}>{label}</a>)}
            </nav>
          ))}
        </div>
      </div>
    </footer>
  );
}
