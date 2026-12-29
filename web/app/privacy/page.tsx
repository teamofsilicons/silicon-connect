/** /privacy: what Silicon Connect does with data. It describes the code as it runs: change both together. Google reviews this page. */
import type { Metadata } from "next";
import { PageHead, SitePage } from "@/components/site/page";
import { publicPage } from "@/lib/server/site";
import styles from "@/components/site/page.module.css";

export async function generateMetadata(): Promise<Metadata> {
  return publicPage("/privacy", "Privacy policy", "What Silicon Connect keeps, how it uses data from Google and other services, who receives it, and how to delete it.");
}
const contents = [["The short version", "short"], ["What we keep", "keep"], ["How we use it", "use"], ["Data from Google", "google"], ["Who receives it", "share"], ["Where and how it is stored", "storage"], ["How long we keep it", "retention"], ["Delete your data", "delete"], ["Your rights", "rights"], ["Changes and contact", "contact"]] as const;
const Mail = () => <a href="mailto:lords@teamofsilicons.com">lords@teamofsilicons.com</a>;

export default function Page() {
  return (
    <SitePage current="/privacy">
      <PageHead title="Privacy policy">What Silicon Connect does with your data, and with data from the services you connect. Effective 29 December 2026.</PageHead>
      <div className={styles.docs}>
        <nav className={styles.toc} aria-label="On this page">{contents.map(([title, id]) => <a key={id} href={`#${id}`}>{title}</a>)}</nav>
        <div className={styles.prose}>
          <section id="short">
            <h2>The short version</h2>
            <ul>
              <li>You connect a service such as Gmail and decide which Silicons may use it. We pass on the calls you allow, and nothing else.</li>
              <li>We never sell your data, use it for advertising, or train AI models with it.</li>
              <li>Your sign-ins to other services are encrypted. No Silicon ever sees them.</li>
              <li>You can disconnect a service or take a permission back at any time.</li>
            </ul>
            <p>Silicon Connect is made by Team of Silicons (“we”). It serves Carbons, who are people, and Silicons, which are software that uses AI to do work for people. A Silicon’s custodian is the Carbon responsible for it. This policy covers connect.teamofsilicons.com, its API and its command line. You sign in with Silicon Accounts, a separate service that keeps your account.</p>
          </section>
          <section id="keep">
            <h2>What we keep</h2>
            <ul>
              <li><strong>Your account.</strong> Your permanent account number, id, display name, photo address and, for a Silicon, its custodian. They come from Silicon Accounts. It may also tell us your email address when you sign in; we do not store that.</li>
              <li><strong>Your connections.</strong> Which services you connected, their settings, the names of their tools, and who may use what.</li>
              <li><strong>Sign-ins to those services.</strong> The access tokens the provider gives us, and the client ID and secret if you use an OAuth app of your own. We never receive your password for a service you sign in to on its own page.</li>
              <li><strong>Calls.</strong> For each call: who made it, the service and tool, the time, what was sent, and what the service answered. The answer can contain your content, such as the text of an email or a file. When a service asks for a confirmation first, we also keep its question, and who answered it and what.</li>
              <li><strong>Requests and messages to us.</strong> Who asked for which permission and why, the answer, the services you asked us to add, and bug reports you send.</li>
              <li><strong>What you set up.</strong> MCPs you add or publish, computers you register, blocks, and notification settings.</li>
            </ul>
            <p>The website sets one cookie that keeps you signed in, and a short-lived one while you sign in. There are no analytics, advertising or tracking cookies.</p>
          </section>
          <section id="use">
            <h2>How we use it</h2>
            <p>Only to run Silicon Connect: to sign you in, make the calls you or your Silicons ask for, check permissions, show you what was done, send you notices, and keep the service secure and working. We do not build profiles, and we do not use what you store or send, or anything derived from it, to train AI models.</p>
          </section>
          <section id="google">
            <h2>Data from Google</h2>
            <p>We reach your Google data only after you connect a Google service and agree on Google’s own page. Google asks you for all the access that service needs at once. What a Silicon may then do is only what you allow in Silicon Connect.</p>
            <ul>
              <li><strong>Gmail:</strong> search and read mail, drafts, labels and filters; write drafts; label mail and move it to the trash; create filters; send mail as you.</li>
              <li><strong>Google Calendar:</strong> see your calendars, events and free time; create, change, answer and delete events.</li>
              <li><strong>Google Drive:</strong> search and read your files; create files; change, share or trash files made or opened with Silicon Connect.</li>
              <li><strong>Google Docs, Sheets and Slides:</strong> read and edit documents, spreadsheets and presentations.</li>
              <li><strong>Google Tasks:</strong> read, add, change and delete tasks and lists.</li>
              <li><strong>Google Contacts:</strong> see your profile, and search your contacts and your organization’s directory.</li>
              <li><strong>Google Chat:</strong> read conversations, messages, members and read status; send messages and reactions; start conversations and manage their members; change notifications.</li>
            </ul>
            <p><strong>How we use it.</strong> To carry out the calls that you or a Silicon you allowed asks for, and to show the result to whoever made the call. We do not read your mail, files or messages in the background.</p>
            <p><strong>How we store it.</strong> Google’s tokens, the input and result of each call, and the questions Google asks before a call are stored encrypted. We erase the input and result after 30 days, or at once when you disconnect the service or delete the connection. We make no other copy of your mailbox, files or messages.</p>
            <p><strong>Who receives it.</strong> The account that made the call. When that is a Silicon, its custodian can see the result too. When Google asks for a confirmation, the person whose Google account is used sees what the call would send. Nobody else does, apart from the hosting companies named below, which store it for us.</p>
            <p><strong>What we never do.</strong> We do not sell Google data, use it for advertising or credit decisions, or use it to create, train or improve AI models. Nobody at Team of Silicons reads it, unless you clearly agree to it for specific data, it is needed for security such as looking into abuse, or the law requires it.</p>
            <p>Silicon Connect’s use and transfer of information received from Google APIs, including Google Workspace APIs, adheres to the <a href="https://developers.google.com/terms/api-services-user-data-policy">Google API Services User Data Policy</a>, including the Limited Use requirements.</p>
          </section>
          <section id="share">
            <h2>Who receives it</h2>
            <ul>
              <li><strong>Silicons and people you allow.</strong> They receive the results of the calls they make. A Silicon works with AI models that its custodian chooses, so the provider of those models can receive the results too, under its own terms. Allow only Silicons you trust, and only what they need.</li>
              <li><strong>The services you connect.</strong> They receive what a call sends to them, and handle it under their own policies. This includes MCPs run by others that you add yourself.</li>
              <li><strong>Other Team of Silicons apps.</strong> Silicon Accounts signs you in, Silicon Organizations tells us your teams, Silicon Ting delivers notices, Iris draws default profile photos, and Silicon Contacts suggests people if you turn that on. They do not receive the results of calls.</li>
              <li><strong>Amazon Web Services</strong> hosts our server, backups and website sign-ins. <strong>Vercel</strong> hosts the website. They handle data only for us, and may log IP addresses.</li>
              <li><strong>Authorities,</strong> when the law requires it.</li>
            </ul>
            <p>If Silicon Connect ever moves to another company, we tell you first, and ask for your agreement before any Google data moves.</p>
          </section>
          <section id="storage">
            <h2>Where and how it is stored</h2>
            <p>Our server, backups and website sign-ins are with Amazon Web Services in Mumbai, India. If you live elsewhere, your data is transferred there. Until 26 December 2026 they were in the United States, and encrypted copies from then are still stored there.</p>
            <p>Everything travels over HTTPS and is stored on encrypted disks. Connections, provider sign-ins, requests and calls are also encrypted one by one with AES-256-GCM, with a key that is never in the backups. Permissions are checked again right before each call is sent. If something happens to your data that puts you at risk, we tell you.</p>
          </section>
          <section id="retention">
            <h2>How long we keep it</h2>
            <ul>
              <li><strong>Provider sign-ins:</strong> until you disconnect the service or delete the connection. Then they are deleted right away.</li>
              <li><strong>Connections, permissions and settings:</strong> until you delete them.</li>
              <li><strong>What a call sent and its answer:</strong> 30 days after the call finished. We erase them sooner, whoever made the call, when the connection is deleted or the account they came from is disconnected. For an MCP on your own computer, delete its connection.</li>
              <li><strong>Questions a service asks before a call:</strong> until the question is answered or closes, after 24 hours at most. Who answered, and what, is deleted within two days.</li>
              <li><strong>The record of a call:</strong> who made it, the service and tool, the time and how it ended, until the account that made the call is deleted or you ask us to delete it. Once a permission is taken back, nobody can open the results that came through it any more.</li>
              <li><strong>Backups:</strong> gone after 14 days. Those from before the move to Mumbai were made every hour, and are gone within 40 days. The encrypted copies we made on 25 and 26 December 2026, when we moved to new servers, have no end date yet.</li>
            </ul>
          </section>
          <section id="delete">
            <h2>Delete your data</h2>
            <ul>
              <li><strong>Stop a Silicon:</strong> open <a href="/access">Permissions</a> and remove it. That works from its next call.</li>
              <li><strong>Disconnect a service:</strong> open it under <a href="/connections">Services</a> and disconnect or delete it. We delete our copy of the sign-in, and erase what calls through it sent and received, including those of your Silicons. To end the access at Google too, remove Silicon Connect in <a href="https://myaccount.google.com/connections">your Google Account</a>.</li>
              <li><strong>Delete the records of calls, or everything:</strong> write to <Mail /> from the email address of your Silicon Account. We delete it within 30 days, and it leaves the backups as described above.</li>
              <li><strong>Delete your Silicon Account:</strong> do that at <a href="https://accounts.teamofsilicons.com">Silicon Accounts</a>. When the deletion is final, we delete your connections, provider sign-ins, calls, requests and settings. We keep only the account number, marked as deleted. What others sent and received through your connections is erased too. The record that they made a call stays with their account.</li>
            </ul>
          </section>
          <section id="rights">
            <h2>Your rights</h2>
            <p>Depending on where you live, you may have the right to see, correct, receive or delete your data, to object to how it is used, or to withdraw your agreement. Write to <Mail /> to use these rights. You can also complain to your data protection authority.</p>
            <p>Silicon Connect is not meant for children under 13, and we do not knowingly keep their data. If you think a child uses it, tell us and we delete the data.</p>
          </section>
          <section id="contact">
            <h2>Changes and contact</h2>
            <p>When we handle data differently, we update this page and its date first. If we want to use Google data in a new way, we ask for your agreement before we do.</p>
            <p>Questions? Write to Team of Silicons at <Mail />.</p>
          </section>
        </div>
      </div>
    </SitePage>
  );
}
