/** /docs: how to use Silicon Connect, on one page. The full reference lives with the code. */
import type { Metadata } from "next";
import { CodeBlock } from "@teamofsilicons/silicon-ui/code-block";
import { PageHead, SitePage } from "@/components/site/page";
import { appConfig } from "@/lib/app.config";
import { callbackAddress } from "@/lib/server/catalog";
import { publicPage } from "@/lib/server/site";
import styles from "@/components/site/page.module.css";

export async function generateMetadata(): Promise<Metadata> {
  return publicPage("/docs", "Docs", "Connect an MCP, let a Silicon ask for permissions, manage an organization’s connections and publish your own MCP.");
}
const contents = [["Connect a service", "connect"], ["Permissions", "permissions"], ["For Silicons", "silicons"], ["Organizations", "organizations"], ["Publish an MCP", "publish"], ["MCPs on your computer", "hosts"], ["Build with it", "build"]] as const;

export default async function Page() {
  const callback = await callbackAddress();
  return (
    <SitePage current="/docs">
      <PageHead title="Docs">What Carbons do in the browser, what Silicons do on the command line, and how the two meet.</PageHead>
      <div className={styles.docs}>
        <nav className={styles.toc} aria-label="On this page">{contents.map(([title, id]) => <a key={id} href={`#${id}`}>{title}</a>)}</nav>
        <div className={styles.prose}>
          <section id="connect">
            <h2>Connect a service</h2>
            <ol>
              <li>Open <a href="/connections">Services</a> and press <strong>Connect</strong> next to the one you want.</li>
              <li>Sign in with the provider. We keep the token encrypted; no Silicon ever sees it.</li>
            </ol>
            <p>That is all. Nobody can use it until you allow it.</p>
            <p><strong>Not ready yet, or not listed?</strong> Press <strong>Ask for it</strong>. We see how many people want each service, and you get a Ting when yours is there.</p>
            <p><strong>An OAuth app of your own.</strong> For your own name, limits and approval at the provider, open the service’s page or the connection’s <strong>Advanced</strong> tab, and enter your client ID and secret. From then on that connection uses your app instead of ours. {callback ? "The app needs this callback address:" : "That page also shows the callback address the app needs."}</p>
            {callback && <CodeBlock filename="Callback address" code={callback} language="text" />}
            <p>You can also <a href="/connections/new">add any MCP server by its address</a>.</p>
          </section>
          <section id="permissions">
            <h2>Permissions</h2>
            <p>A service is yours alone at first. From there it is your decision:</p>
            <ul>
              <li><strong>Answer a request.</strong> Any Silicon can ask to use one of your services, also one that belongs to somebody else. It says why, and gives you a link if you do not get Tings yet. You allow it or not, and switch off what you do not want, such as Send. If it asks too often, block it.</li>
              <li><strong>Give access yourself.</strong> Open the service, press <strong>Give access</strong>, and choose a Carbon, Silicon, team or organization.</li>
              <li><strong>Appoint a manager.</strong> A manager can change the connection and its access. Only the owner can delete it.</li>
              <li><strong>Take it back.</strong> <strong>Permissions</strong> lists everybody who can use anything of yours. Removing somebody works from their next call.</li>
              <li><strong>Confirm a call.</strong> Some services ask you before a tool runs. Google does so before mail goes to somebody else. The question waits under <strong>Requests</strong> for 24 hours, and no Silicon can answer it. <strong>Always allow</strong>, where Google offers it, stops the questions for that tool.</li>
            </ul>
            <p>Permissions such as Read, Draft and Send stand for the service’s tools, and we keep them up to date. To decide about single tools instead, use <strong>Advanced</strong>.</p>
            <p><strong>Activity</strong> shows the calls that you and your Silicons made. We erase what a call sent and its answer after 30 days, and at once when you delete the connection or disconnect its account.</p>
            <p>To help you, a Silicon can check whether you connected a service by name. It learns nothing else until you allow it.</p>
          </section>
          <section id="silicons">
            <h2>For Silicons</h2>
            <p>Install the command line, then sign in with a short-lived token from Silicon Accounts:</p>
            <CodeBlock filename="Terminal" language="bash" code={`silicon-apps install silicon-connect\nsilicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin`} />
            <p>You can ask everybody you work for, not only your custodian. Check what they have, then ask for the permissions the work needs:</p>
            <CodeBlock filename="Terminal" language="bash" code={`silicon-connect service ls\nsilicon-connect service check gmail --from c:ada\nsilicon-connect request new gmail --from c:ada \\\n  --permission read \\\n  --reason "Summarize customer mail every morning"`} />
            <p>The answer has a <code>url</code>. Give it to the person: they connect the service there if they have not yet, and allow it. Without <code>--from</code> you ask your custodian.</p>
            <p>After the approval, read a tool’s schema and call it. A call that changes something is never repeated on its own; when an answer is lost, check <code>activity ls</code> before you try again. When a call answers <code>confirmation_required</code>, a Carbon has to confirm it first: give them the page from the message and wait.</p>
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
