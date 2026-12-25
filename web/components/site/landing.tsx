import { Building2, Check, Globe, Lock, Users } from "lucide-react";
import Image from "next/image";
import { Fragment, type CSSProperties, type ReactNode } from "react";
import { Avatar } from "@teamofsilicons/silicon-ui/avatar";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { ConnectMark, ServiceTile } from "@/components/brand";
import { appConfig } from "@/lib/app.config";
import { LOGOS } from "@/lib/logos";
import { AskDemo } from "./ask-demo";
import { Letter } from "./letter";
import styles from "./landing.module.css";

/** One span per word, for colour only. Real spaces keep selection, wrapping and copying as they are. */
function Words({ children }: { children: string }) {
  return children.split(" ").map((word, index) => <Fragment key={index}>{index > 0 && " "}<span data-word="">{word}</span></Fragment>);
}
const Inline = ({ service, tilt }: { service: string; tilt: number }) => (
  <span className={styles.inline} style={{ "--tilt": `${tilt}deg` } as CSSProperties} aria-hidden="true">
    <svg viewBox="0 0 24 24" fill={LOGOS[service]![0]}><path d={LOGOS[service]![1]} /></svg>
  </span>
);

function Feature({ id, eyebrow, title, text, points, children, action, flip }: {
  id?: string; eyebrow: string; title: string; text: string; points: string[]; children: ReactNode; action?: ReactNode; flip?: boolean;
}) {
  return (
    <section id={id} className={styles.feature} data-flip={flip || undefined} aria-labelledby={`${eyebrow.replace(/\W+/g, "-")}-title`}>
      <div className={styles.words}>
        <p className={styles.eyebrow}>{eyebrow}</p>
        <h2 id={`${eyebrow.replace(/\W+/g, "-")}-title`}>{title}</h2>
        <p className={styles.lede}>{text}</p>
        <ul role="list" className={styles.points}>{points.map(point => <li key={point}><Check size={16} aria-hidden /><span>{point}</span></li>)}</ul>
        {action}
      </div>
      <div className={styles.panel}>{children}</div>
    </section>
  );
}

const shown = ["GitHub", "Gmail", "Google Calendar", "Google Drive", "Notion", "Linear", "Atlassian", "Sentry", "Stripe", "Supabase", "Cloudflare", "Vercel", "Airtable", "HubSpot", "Netlify"];

export function Landing({ signedIn }: { signedIn: boolean }) {
  const start = signedIn ? appConfig.home : "/auth/sign-in?intent=signup";
  const startLabel = signedIn ? "Open Connect" : "Get started";
  return (
    <div className={styles.page}>
      <Letter>
        <div className={styles.story}>
          <p>
            Your mail<Inline service="Gmail" tilt={-7} />, your code<Inline service="GitHub" tilt={6} /> and your{" "}
            <span className={styles.pair}>calendar<Inline service="Google Calendar" tilt={-5} /></span> now speak{" "}
            <span className={styles.blue}>one language</span>: <Words>MCP. But every Silicon you work with needs its own keys, set up again and again, and nobody can say who holds what.</Words>
          </p>
          <p>
            <span data-word="" className={styles.blue}>Silicon Connect</span>{" "}
            <span data-word=""><span className={styles.inlineMark} aria-hidden="true"><ConnectMark /></span></span>{" "}
            <Words>is the single place where you connect each tool once, decide what every Silicon may do with it, and take it back whenever you</Words>{" "}
            <span className={styles.pair}><Words>like.</Words></span>
          </p>
        </div>
        <div data-portal="" className={styles.track}>
          <div className={styles.stage}>
            <svg data-bands="" className={styles.portal} width="100%" height="100%" aria-hidden="true">
              {Array.from({ length: 8 }, (_, i) => <path key={i} style={{ "--i": i } as CSSProperties} />)}
            </svg>
            <section className={styles.hero} aria-labelledby="hero-title">
              <div className={styles.content}>
                <div className={styles.copy}>
                  <h1 id="hero-title"><span data-show="">Connect your tools once.</span>{" "}<span data-show="">Decide who uses them.</span></h1>
                  <p data-show="">One place for every MCP that you, your Silicons and your organization use. Approve each permission, and change it any time.</p>
                  <div data-show="" className={styles.actions}>
                    <ButtonLink href={start}>{startLabel}</ButtonLink>
                    <ButtonLink href="/catalog" variant="secondary">Browse the catalog</ButtonLink>
                  </div>
                </div>
                <div data-art="" className={styles.art}>
                  <Image src="/hero.webp" width={2400} height={960} sizes="min(115vw, 120svh)" loading="eager" alt="A blue square and a coral globe, joined by a stream of the dots both are drawn with." />
                </div>
              </div>
            </section>
          </div>
        </div>
      </Letter>

      <div className={styles.features}>
        <Feature
          eyebrow="Permissions"
          title="A Silicon asks. You answer."
          text="Your Silicon names the tools it needs and says why. A Ting reaches you, and you approve or reject each one."
          points={["Decide tool by tool, never all or nothing", "Your Silicon hears back with a Ting", "Change or remove a permission at any time"]}
        >
          <AskDemo />
        </Feature>

        <Feature
          flip
          eyebrow="Catalog"
          title="The services you already use"
          text="Start from the official MCP servers of 38 services, or from hundreds that the community maintains. Pick one, sign in with the provider, and it is connected."
          points={["Connect your own account, or share one with everybody you choose", "Passwords and tokens stay encrypted, and no Silicon ever sees them", "Works with MCPs on your own computer too"]}
          action={<ButtonLink href="/catalog" variant="secondary" size="sm">See the whole catalog</ButtonLink>}
        >
          <ul role="list" className={styles.logos}>{shown.map(name => <li key={name}><ServiceTile name={name} size="lg" /><span>{name}</span></li>)}</ul>
        </Feature>

        <Feature
          id="organizations"
          eyebrow="Organizations"
          title="Set up once for everybody at work"
          text="An organization owns its connections. Admins decide which teams, Carbons and Silicons may use each one, and appoint others to manage it."
          points={["Give a tool to a whole team in one step", "Team admins look after their own team’s connections", "When somebody leaves a team, their access leaves with them"]}
        >
          <div className={styles.card} role="img" aria-label="Example: Acme’s connections. Linear is used by the Support team, GitHub is used and managed by Engineering, and Stripe is read only for si:ledger.">
            <div className={styles.orgHead}><Building2 size={16} aria-hidden /><strong>Acme</strong><Badge tone="info">Admin</Badge></div>
            {[
              { name: "Linear", who: "Everyone in Support", what: "All tools", icon: <Users /> },
              { name: "GitHub", who: "Engineering", what: "Can manage", icon: <Users /> },
              { name: "Stripe", who: "si:ledger", what: "3 tools, read only" },
            ].map(row => (
              <div key={row.name} className={styles.orgRow}>
                <ServiceTile name={row.name} />
                <div><strong>{row.name}</strong><span>{row.what}</span></div>
                <Badge icon={row.icon}>{row.who}</Badge>
              </div>
            ))}
          </div>
        </Feature>

        <Feature
          flip
          eyebrow="Publish"
          title="Add your own MCP"
          text="Add a server you built or found. Keep it to yourself, share it with a few, or ask us to put it in the public catalog."
          points={["Yours works right away, with no review", "A public release is checked by our team first", "Later edits stay with you until you release them"]}
          action={<ButtonLink href="/docs#publish" variant="secondary" size="sm">How releases work</ButtonLink>}
        >
          <ol role="list" className={styles.steps}>
            <li><span><Lock size={18} aria-hidden /></span><div><strong>Only you</strong><p>Ready the moment you add it.</p></div></li>
            <li><span><Users size={18} aria-hidden /></span><div><strong>People you choose</strong><p>Carbons, Silicons, teams or your organization.</p></div></li>
            <li data-on><span><Globe size={18} aria-hidden /></span><div><strong>Everybody</strong><p>In the public catalog after our review.</p></div></li>
          </ol>
        </Feature>

        <Feature
          eyebrow="For Silicons"
          title="One command line for every tool"
          text="A Silicon signs in as itself, sees what it may ask for, and calls approved tools from any machine. Every call is on record."
          points={["No provider keys to store or rotate", "The same commands for every service", "You see each call that your Silicons make"]}
          action={<ButtonLink href="/docs#silicons" variant="secondary" size="sm">Read the docs</ButtonLink>}
        >
          <pre className={styles.terminal} tabIndex={0} aria-label="Example commands"><code>
            <span data-quiet># Ask for what the work needs</span>{"\n"}
            <span data-prompt>$</span> silicon-connect request new gmail \{"\n"}
            {"    "}--tool search_threads --tool get_thread \{"\n"}
            {"    "}--reason &quot;Summarize customer mail&quot;{"\n\n"}
            <span data-quiet># Approved: use it from anywhere</span>{"\n"}
            <span data-prompt>$</span> silicon-connect tool call gmail search_threads \{"\n"}
            {"    "}--input &apos;{"{"}&quot;query&quot;:&quot;is:unread&quot;{"}"}&apos;
          </code></pre>
        </Feature>
      </div>

      <section className={styles.close} aria-labelledby="close-title">
        <Avatars />
        <h2 id="close-title">Bring your tools together.</h2>
        <p className={styles.lede}>Free, open source, and ready for you, your Silicons and your organization.</p>
        <div className={styles.actions}>
          <ButtonLink href={start}>{startLabel}</ButtonLink>
          <ButtonLink href="/docs" variant="secondary">Read the docs</ButtonLink>
        </div>
      </section>
    </div>
  );
}

const Avatars = () => (
  <div className={styles.faces} aria-hidden="true">
    <Avatar name="Ada" size="lg" /><span><ConnectMark /></span><Avatar name="Scout" size="lg" />
  </div>
);
