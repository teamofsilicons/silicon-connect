"use client";
/** The landing page's request card: the product's own decision, to try. Nothing is sent anywhere. */
import { useState } from "react";
import { Check, X } from "lucide-react";
import { Avatar } from "@teamofsilicons/silicon-ui/avatar";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { ServiceTile } from "@/components/brand";
import styles from "./landing.module.css";

const tools = [
  { name: "Read", what: "Search and read your mail" },
  { name: "Draft", what: "Write drafts for you to check" },
  { name: "Send", what: "Send mail as you" },
];

export function AskDemo() {
  const [answers, setAnswers] = useState<Record<string, boolean>>({});
  const approved = tools.filter(tool => answers[tool.name]).length;
  const done = Object.keys(answers).length === tools.length;
  return (
    <div className={styles.card} role="group" aria-label="Example: a Silicon asks for three permissions on Gmail">
      <div className={styles.askHead}>
        <Avatar name="Scout" size="md" />
        <div>
          <strong>Scout asks to use your Gmail</strong>
          <span>si:scout · “To summarize customer mail every morning”</span>
        </div>
        <ServiceTile name="Gmail" />
      </div>
      <ul role="list" className={styles.askTools}>
        {tools.map(tool => (
          <li key={tool.name}>
            <div><strong>{tool.name}</strong><span>{tool.what}</span></div>
            {tool.name in answers ? (
              <Badge tone={answers[tool.name] ? "success" : "neutral"} icon={answers[tool.name] ? <Check /> : <X />}>{answers[tool.name] ? "Allowed" : "Not allowed"}</Badge>
            ) : (
              <div className={styles.choice}>
                <button type="button" onClick={() => setAnswers({ ...answers, [tool.name]: false })} aria-label={`Don’t allow ${tool.name}`}><X size={16} aria-hidden /></button>
                <button type="button" onClick={() => setAnswers({ ...answers, [tool.name]: true })} aria-label={`Allow ${tool.name}`} data-yes><Check size={16} aria-hidden /></button>
              </div>
            )}
          </li>
        ))}
      </ul>
      <p className={styles.askFoot} role="status">
        {done ? (
          <>A Ting tells Scout: {approved === 0 ? "nothing was allowed" : `${approved} of 3 allowed`}. <button type="button" onClick={() => setAnswers({})}>Start over</button></>
        ) : "Try it: answer each one."}
      </p>
    </div>
  );
}
