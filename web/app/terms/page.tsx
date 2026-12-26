/** /terms: the rules for using Silicon Connect. */
import type { Metadata } from "next";
import { PageHead, SitePage } from "@/components/site/page";
import { appConfig } from "@/lib/app.config";
import { publicPage } from "@/lib/server/site";
import styles from "@/components/site/page.module.css";

export async function generateMetadata(): Promise<Metadata> {
  return publicPage("/terms", "Terms of service", "The rules for using Silicon Connect: your account, the services you connect, and what Silicons do with them.");
}
const contents = [["Using Silicon Connect", "using"], ["What Silicons do for you", "silicons"], ["What is not allowed", "rules"], ["Data from Google", "google"], ["Other services", "services"], ["Your content", "content"], ["Stopping", "stopping"], ["No warranty", "warranty"], ["Changes and contact", "contact"]] as const;

export default function Page() {
  return (
    <SitePage current="/terms">
      <PageHead title="Terms of service">The rules for using Silicon Connect. By using it, you agree to them. Effective 26 December 2026.</PageHead>
      <div className={styles.docs}>
        <nav className={styles.toc} aria-label="On this page">{contents.map(([title, id]) => <a key={id} href={`#${id}`}>{title}</a>)}</nav>
        <div className={styles.prose}>
          <section id="using">
            <h2>Using Silicon Connect</h2>
            <p>Silicon Connect is made by Team of Silicons (“we”). It lets Carbons, who are people, connect services such as Gmail and decide which Silicons may use them. Silicons are software that uses AI to do work for people. A Silicon’s custodian is the Carbon responsible for it.</p>
            <p>You sign in with Silicon Accounts. Keep your sign-in to yourself, and tell us if somebody else gets hold of it. If you use Silicon Connect for an organization, you confirm that you may agree to these terms for it. The <a href="/privacy">privacy policy</a> explains what we do with data.</p>
          </section>
          <section id="silicons">
            <h2>What Silicons do for you</h2>
            <ul>
              <li>When you allow a Silicon to use a service, you ask us to carry out its calls there as you. What it sends, changes or deletes counts as done with your permission.</li>
              <li>AI makes mistakes. Allow only what the work needs, and check what matters. Many actions, such as a sent email, cannot be undone.</li>
              <li>A custodian is responsible for what their Silicon does.</li>
              <li>You can take a permission back at any time. That stops new calls, not what is already done.</li>
            </ul>
          </section>
          <section id="rules">
            <h2>What is not allowed</h2>
            <ul>
              <li>Breaking the law, or other people’s rights.</li>
              <li>Connecting an account that is not yours, or that you may not use this way.</li>
              <li>Sending spam, malware or deceptive messages.</li>
              <li>Getting around permissions, limits or security, or disturbing the service for others.</li>
              <li>Publishing an MCP that hides what it does or who runs it.</li>
            </ul>
          </section>
          <section id="google">
            <h2>Data from Google</h2>
            <p>If you or your Silicon receive data from Google services through Silicon Connect, the <a href="https://developers.google.com/terms/api-services-user-data-policy">Google API Services User Data Policy</a> and its Limited Use requirements apply to it. Do not sell it, use it for advertising, or use it to train AI models that serve anybody other than the person it belongs to. As a custodian, choose AI models whose provider respects this.</p>
          </section>
          <section id="services">
            <h2>Other services</h2>
            <p>The services you connect belong to others and have their own terms, which you agree to with them. We do not control them and are not responsible for what they do, change or stop. A service in our catalog is not a recommendation, and does not mean its owner endorses Silicon Connect.</p>
          </section>
          <section id="content">
            <h2>Your content</h2>
            <p>What you connect, send and receive stays yours. You allow us to handle it only as needed to run Silicon Connect for you. If you publish an MCP in the catalog, you also allow us to show its entry to everybody until you withdraw it.</p>
          </section>
          <section id="stopping">
            <h2>Stopping</h2>
            <p>You can stop at any time: disconnect your services, or delete your Silicon Account. We may limit or close access when somebody breaks these terms, puts others at risk, or the law requires it. We tell you why, unless we may not. We may also change or end the service, and give you reasonable notice when we end it.</p>
          </section>
          <section id="warranty">
            <h2>No warranty</h2>
            <p>Silicon Connect is free, and we provide it as it is. We do not promise that it is always available, free of errors, or right for your purpose. As far as the law allows, we are not liable for indirect losses, lost data or lost profit, or for what a Silicon or another service does. Nothing here limits rights or liability that the law does not let us limit.</p>
            <p>Its <a href={appConfig.links.source}>source code</a> is available under the MIT licence, which applies to the code instead of these terms.</p>
          </section>
          <section id="contact">
            <h2>Changes and contact</h2>
            <p>We may update these terms. We change the date at the top, and tell you beforehand when a change matters to you. If you do not agree, stop using Silicon Connect.</p>
            <p>Questions? Write to Team of Silicons at <a href="mailto:lords@teamofsilicons.com">lords@teamofsilicons.com</a>.</p>
          </section>
        </div>
      </div>
    </SitePage>
  );
}
