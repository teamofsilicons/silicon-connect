"use client";
/** Hosts (your own computers) and Settings (Tings, contacts, who may share with your Silicons). */
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { CodeBlock } from "@teamofsilicons/silicon-ui/code-block";
import { ConfirmMorph } from "@teamofsilicons/silicon-ui/confirm-morph";
import { Switch } from "@teamofsilicons/silicon-ui/switch";
import { connect } from "@/lib/connect";
import { notify } from "@/lib/notify";
import { PersonPicker } from "./people";
import { Ago, Box, Failure, Loaded, Row, Screen, Section, Who, nameOf, styles, useChange } from "./ui";

export function Hosts() {
  const query = useQuery({ queryKey: ["hosts"], queryFn: connect.hosts, refetchInterval: 15_000 });
  const remove = useChange((id: string) => connect.removeHost(id), "Computer removed");
  return (
    <Screen title="Hosts">
      <p className={styles.quiet}>A host is a computer of yours that runs MCPs. It dials out to Silicon Connect, so nothing on your network has to be opened.</p>
      <Loaded query={query}>
        {hosts => hosts.length > 0 ? (
          <Box>{hosts.map(host => <Row key={host.id} title={host.name} note={<>{nameOf(host.owner)}. Last seen: <Ago at={host.last_seen} /></>} end={<><Badge tone={host.online ? "success" : "neutral"}>{host.online ? "Online" : "Offline"}</Badge>{host.can_manage && <ConfirmMorph label="Remove" confirmLabel="Remove" prompt={`Remove ${host.name}?`} onConfirm={() => remove.mutateAsync(host.id)} />}</>} />)}</Box>
        ) : null}
      </Loaded>
      <Section title="Add a computer" text="Run these on the computer itself. The last one keeps it reachable while the computer is on.">
        <CodeBlock filename="Terminal" language="bash" code={"silicon-apps install silicon-connect\nsilicon-connect login\nsilicon-connect host new my-laptop"} />
      </Section>
    </Screen>
  );
}

export function Settings() {
  const me = useQuery({ queryKey: ["me"], queryFn: connect.me });
  const tings = useQuery({ queryKey: ["tings"], queryFn: connect.tings });
  const people = useQuery({ queryKey: ["people"], queryFn: connect.people });
  const setTings = useChange((on: boolean) => connect.setTings(on), "Saved");
  const setContacts = useChange((on: boolean) => connect.useContacts(on), "Saved");
  return (
    <Screen title="Settings">
      <Section title="Notifications">
        <Loaded query={tings}>
          {state => (
            <>
              <Box><Row title="Send me Tings" note="When somebody asks for a permission, when a request of yours is answered, and about services and releases you asked for." end={<Switch aria-label="Send me Tings" checked={state.subscribed} disabled={setTings.isPending} onCheckedChange={on => setTings.mutate(on)} />} /></Box>
              <div className={styles.actions}><ButtonLink size="sm" variant="secondary" href={state.manage_url}>Choose how Tings reach you</ButtonLink></div>
            </>
          )}
        </Loaded>
      </Section>
      <Section title="Contacts">
        <Loaded query={people}>
          {state => <Box><Row title="Use Silicon Contacts" note="Suggests people from your address book when you give access." end={<Switch aria-label="Use Silicon Contacts" checked={state.connected} disabled={setContacts.isPending} onCheckedChange={on => setContacts.mutate(on)} />} /></Box>}
        </Loaded>
      </Section>
      <Allowed own={me.data?.kind === "silicon" ? me.data.id || me.data.uuid : ""} />
    </Screen>
  );
}

/** A Silicon takes shared connections only from its custodian's circle and whoever is allowed here. */
function Allowed({ own }: { own: string }) {
  const [picked, setPicked] = useState("");
  const silicon = own || picked;
  const [who, setWho] = useState("");
  const list = useQuery({ queryKey: ["allow", silicon], queryFn: () => connect.allowances(silicon), enabled: silicon !== "" });
  const add = useChange(() => connect.allow(silicon, who), () => { setWho(""); notify.success("Allowed"); }, true);
  const remove = useChange((account: string) => connect.disallow(silicon, account), "Removed");
  return (
    <Section title="Who may share with your Silicons" text="You, your Silicons and your organization always can. Anybody else has to be allowed here first, so that no stranger hands tools to a Silicon of yours.">
      {!own && <PersonPicker label="Silicon" value={picked} onChange={setPicked} kind="silicon" />}
      {silicon && (
        <>
          <Loaded query={list}>{items => items.length > 0 ? <Box>{items.map(item => <Row key={item.account.uuid} title={<Who account={item.account} />} end={<ConfirmMorph label="Remove" confirmLabel="Remove" prompt="Stop allowing them?" onConfirm={() => remove.mutateAsync(item.account.uuid)} />} />)}</Box> : <p className={styles.quiet}>Nobody else is allowed.</p>}</Loaded>
          <form className={styles.form} onSubmit={event => { event.preventDefault(); add.mutate(); }}>
            <PersonPicker label="Allow" value={who} onChange={setWho} />
            {add.error && <Failure error={add.error} />}
            <div className={styles.actions}><Button type="submit" size="sm" variant="secondary" disabled={!who} loading={add.isPending}>Allow</Button></div>
          </form>
        </>
      )}
    </Section>
  );
}
