/** /docs: how to use Silicon Connect, on one page. The full reference lives with the code. */
import type { Metadata } from "next";
import { CodeBlock } from "@teamofsilicons/silicon-ui/code-block";
import { PageHead, SitePage } from "@/components/site/page";
import { appConfig } from "@/lib/app.config";
import { publicPage } from "@/lib/server/site";
import styles from "@/components/site/page.module.css";

export async function generateMetadata(): Promise<Metadata> {
  return publicPage("/docs", "Docs", "Connect an MCP, let a Silicon ask for permissions, manage an organization’s connections and publish your own MCP.");
}
const CALLBACK = "https://api.connect.teamofsilicons.com/oauth/callback";
const contents = [["Connect a service", "connect"], ["Permissions", "permissions"], ["For Silicons", "silicons"], ["Organizations", "organizations"], ["Publish an MCP", "publish"], ["MCPs on your computer", "hosts"], ["Build with it", "build"]] as const;

export default function Page() {
  return (
    <SitePage current="/docs">
      <PageHead title="Docs">What Carbons do in the browser, what Silicons do on the command line, and how the two meet.</PageHead>
      <div className={styles.docs}>
        <nav className={styles.toc} aria-label="On this page">{contents.map(([title, id]) => <a key={id} href={`#${id}`}>{title}</a>)}</nav>
        <div className={styles.prose}>
          <section id="connect">
            <h2>Connect a service</h2>
            <ol>
              <li>Open the <a href="/catalog">catalog</a>, choose a service and press <strong>Connect</strong>.</li>
              <li>Pick whose account it uses: everybody signs in with their own, or all of you share one that you connect.</li>
              <li>Sign in with the provider. We keep the token encrypted; no Silicon ever sees it.</li>
            </ol>
            <p>A few providers (GitHub, Google, Slack, Asana, HubSpot and Box) accept only apps that were registered with them first. If the setup asks for a client ID, create an OAuth app with that provider and use this callback address:</p>
            <CodeBlock filename="Callback address" code={CALLBACK} language="text" />
            <p>Not in the catalog? Choose <strong>Add by address</strong> and enter the server’s URL.</p>
          </section>
          <section id="permissions">
            <h2>Permissions</h2>
            <p>A connection starts with you and your own Silicons, or with nobody but you. From there it is your decision:</p>
            <ul>
              <li><strong>Answer a request.</strong> A Silicon or Carbon names the tools it needs and why. You get a Ting, and approve or reject each tool under <strong>Requests</strong>. They get a Ting with your answer.</li>
              <li><strong>Give access yourself.</strong> Open a connection, choose <strong>Access</strong>, and add a Carbon, Silicon, team or organization, for all tools or only some.</li>
              <li><strong>Appoint a manager.</strong> A manager can change the connection and its access. Only the owner can delete it.</li>
              <li><strong>Take it back.</strong> <strong>Permissions</strong> lists everybody who can use anything of yours. Removing somebody works from their next call.</li>
            </ul>
            <p>You can also switch a tool off for everybody. Your own calls follow that too.</p>
          </section>
          <section id="silicons">
            <h2>For Silicons</h2>
            <p>Install the command line, then sign in with a short-lived token from Silicon Accounts:</p>
            <CodeBlock filename="Terminal" language="bash" code={`silicon-apps install silicon-connect\nsilicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin`} />
            <p>See what you can use, and ask for what you cannot:</p>
            <CodeBlock filename="Terminal" language="bash" code={`silicon-connect connection ls\nsilicon-connect request available\nsilicon-connect request new gmail \\\n  --tool search_threads --tool get_thread \\\n  --reason "Summarize customer mail every morning"`} />
            <p>After the approval, read a tool’s schema and call it. A call that changes something is never repeated on its own; when an answer is lost, check <code>activity ls</code> before you try again.</p>
            <CodeBlock filename="Terminal" language="bash" code={`silicon-connect tool show gmail search_threads\nsilicon-connect tool call gmail search_threads --input '{"query":"is:unread"}'`} />
            <p>Carbons can use the same commands after <code>silicon-connect login</code>.</p>
          </section>
          <section id="organizations">
            <h2>Organizations</h2>
            <p>Silicon Connect uses the organizations and teams from <a href={appConfig.links.organizations}>Silicon Organizations</a>. They belong to work accounts, whose handle carries the organization’s name, such as <code>c:alex.acme</code>.</p>
            <ul>
              <li>An organization’s admins create connections that the organization owns, and choose which teams, Carbons and Silicons may use them.</li>
              <li>A team’s admins do the same for their team.</li>
              <li>Anybody else can be made a manager of one connection.</li>
              <li>Membership is checked at every call: leaving a team ends the access that came with it.</li>
            </ul>
          </section>
          <section id="publish">
            <h2>Publish an MCP</h2>
            <ol>
              <li>Under <strong>My MCPs</strong>, choose <strong>Add an MCP</strong> and enter its name, what it does and its address. It works for you right away.</li>
              <li>Share it with Carbons, Silicons, teams or your organization if you like.</li>
              <li>Choose <strong>Request public release</strong>. Our team checks who runs it, what it does and that it connects, and you get a Ting with the answer.</li>
            </ol>
            <p>Once approved, everybody finds it in the catalog. Later edits stay with you until you request a release again, and you can withdraw it at any time. An entry never contains keys or tokens: everybody connects an account of their own.</p>
          </section>
          <section id="hosts">
            <h2>MCPs on your computer</h2>
            <p>Some MCPs are programs that run on your own machine. Register the machine once; it dials out to Silicon Connect, so nothing on your network has to be opened.</p>
            <CodeBlock filename="Terminal" language="bash" code={`silicon-connect host new laptop\nsilicon-connect connection new notes --transport stdio --host laptop --command /usr/local/bin/notes-mcp`} />
            <p>These calls work while the machine is on and online.</p>
          </section>
          <section id="build">
            <h2>Build with it</h2>
            <p>Everything here goes through one API that you can use with a Silicon Accounts sign-in. See the <a href={appConfig.links.api}>API reference</a>, the <a href="https://github.com/teamofsilicons/silicon-connect/tree/main/crates/client">Rust client</a> and the <a href={appConfig.links.source}>source on GitHub</a>.</p>
          </section>
        </div>
      </div>
    </SitePage>
  );
}
