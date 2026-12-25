"use client";
/** Permissions: everybody who can use anything you manage. Organization: the same for work, with its teams and admins. */
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Badge } from "@teamofsilicons/silicon-ui/badge";
import { ButtonLink } from "@teamofsilicons/silicon-ui/button-link";
import { ConfirmMorph } from "@teamofsilicons/silicon-ui/confirm-morph";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import SegmentedControl from "@teamofsilicons/silicon-ui/segmented-control";
import { Select } from "@teamofsilicons/silicon-ui/select";
import { appConfig } from "@/lib/app.config";
import { connect, reach, type AccountRef, type ConnectionAccess, type Grant } from "@/lib/connect";
import { plural } from "@/lib/format";
import { StatusBadge } from "./connections";
import { Box, ConnectionTile, Loaded, Row, Screen, Section, Who, kindOf, nameOf, styles, useChange } from "./ui";

const may = (grant: Grant) => (grant.role === "manage" ? "Manages it" : grant.tools ? grant.tools.join(", ") : "Every tool");

export function Permissions() {
  const query = useQuery({ queryKey: ["access"], queryFn: connect.overview });
  const [view, setView] = useState("who");
  const revoke = useChange(({ connection, account }: { connection: string; account: string }) => connect.revoke(connection, account), "Access removed");
  const remove = (item: ConnectionAccess, grant: Grant) => <ConfirmMorph label="Remove" confirmLabel="Remove" prompt="Remove access?" onConfirm={() => revoke.mutateAsync({ connection: item.connection_id, account: grant.account.uuid })} />;
  return (
    <Screen title="Permissions">
      <Loaded query={query}>
        {items => {
          if (items.length === 0) return <EmptyState title="You manage no connections yet" description="Once you add one, everybody who can use it shows here." action={<ButtonLink size="sm" href="/directory">Browse the catalog</ButtonLink>} />;
          const people = new Map<string, { account: AccountRef; uses: { item: ConnectionAccess; grant: Grant }[] }>();
          for (const item of items) for (const grant of item.grants) {
            const entry = people.get(grant.account.uuid) ?? { account: grant.account, uses: [] };
            entry.uses.push({ item, grant });
            people.set(grant.account.uuid, entry);
          }
          return (
            <>
              <div className={styles.actions}><SegmentedControl label="Show" value={view} onValueChange={setView} options={[{ value: "who", label: "By who" }, { value: "connection", label: "By connection" }]} /></div>
              {view === "connection" ? items.map(item => (
                <Section key={item.connection_id} title={item.connection_name} text={reach(item)} action={<ButtonLink size="xs" variant="soft" href={`/connections/${item.connection_id}/access`}>Change</ButtonLink>}>
                  {item.grants.length > 0 && <Box>{item.grants.map(grant => <Row key={grant.account.uuid} title={<Who account={grant.account} />} note={may(grant)} end={remove(item, grant)} />)}</Box>}
                </Section>
              )) : (
                <>
                  {[...people.values()].map(({ account, uses }) => (
                    <Section key={account.uuid} title={nameOf(account)} text={account.kind === "team" || account.kind === "organization" ? kindOf(account) : account.id}>
                      <Box>{uses.map(({ item, grant }) => <Row key={item.connection_id} lead={<ConnectionTile name={item.connection_name} />} title={<a href={`/connections/${item.connection_id}/access`}>{item.connection_name}</a>} note={may(grant)} end={remove(item, grant)} />)}</Box>
                    </Section>
                  ))}
                  {people.size === 0 && <EmptyState title="You added nobody" description="Give access from a connection’s Access page, or approve a request." />}
                  {items.some(item => item.visibility !== "invited") && (
                    <Section title="Open to a whole group" text="Everybody in the group uses these without asking.">
                      <Box>{items.filter(item => item.visibility !== "invited").map(item => <Row key={item.connection_id} href={`/connections/${item.connection_id}/access`} lead={<ConnectionTile name={item.connection_name} />} title={item.connection_name} end={reach(item)} />)}</Box>
                    </Section>
                  )}
                </>
              )}
            </>
          );
        }}
      </Loaded>
    </Screen>
  );
}

export function Organizations() {
  const work = useQuery({ queryKey: ["work"], queryFn: connect.work });
  const [picked, setPicked] = useState("");
  const orgs = work.data?.organizations ?? [];
  const org = orgs.find(item => item.org_id === picked) ?? orgs[0];
  const manages = org && (org.capabilities.admin || org.capabilities.team_admins.length > 0);
  return (
    <Screen title={org?.name ?? "Organization"} actions={manages && <ButtonLink size="sm" href={`/directory?owner=${encodeURIComponent(org.capabilities.admin ? `organization:${org.org_id}` : `team:${org.org_id}/${org.capabilities.team_admins[0]}`)}`}>Add a connection</ButtonLink>}>
      <Loaded query={work}>
        {() => org ? (
          <>
            {orgs.length > 1 && <Select label="Organization" value={org.org_id} onValueChange={setPicked} options={orgs.map(item => ({ value: item.org_id, label: item.name }))} />}
            <OrganizationView key={org.org_id} id={org.org_id} />
          </>
        ) : (
          <EmptyState
            title="Sign in with your work account"
            description="Organizations belong to work accounts, whose handle ends in the organization’s name, such as c:alex.acme. This account has none."
            action={<div className={styles.actions}><ButtonLink size="sm" href="/auth/sign-in?prompt=select_account&return_to=%2Forganizations">Use another account</ButtonLink><ButtonLink size="sm" variant="secondary" href={appConfig.links.organizations}>Open Silicon Organizations</ButtonLink></div>}
          />
        )}
      </Loaded>
    </Screen>
  );
}

function OrganizationView({ id }: { id: string }) {
  const detail = useQuery({ queryKey: ["organization", id], queryFn: () => connect.organization(id) });
  const connections = useQuery({ queryKey: ["connections"], queryFn: connect.connections });
  const belongs = (key: string) => key.replace(/^(organization|team):/, "").split("/")[0] === id;
  return (
    <>
      <Section title="Connections">
        <Loaded query={connections}>
          {all => {
            const items = all.filter(item => ["organization", "team"].includes(item.owner.kind) && belongs(item.owner.id));
            return items.length > 0 ? (
              <Box>{items.map(item => <Row key={item.id} href={`/connections/${item.id}`} lead={<ConnectionTile name={item.name} />} title={item.name} note={item.owner.kind === "team" ? `Belongs to the team ${nameOf(item.owner)}` : item.description} clamp end={<>{item.can_manage && <Badge tone="info">You manage it</Badge>}<StatusBadge status={item.status} /></>} />)}</Box>
            ) : <EmptyState title="No connections yet" description="An admin adds a connection here once, then chooses the teams, Carbons and Silicons that may use it." />;
          }}
        </Loaded>
      </Section>
      <Loaded query={detail}>
        {({ members, teams }) => (
          <>
            <Section title="Teams" text="Teams come from Silicon Organizations. Give one access on a connection’s Access page.">
              {teams.length > 0 ? <Box>{teams.map(team => <Row key={team.id} title={team.name} note={team.admins.length > 0 ? `Admins: ${team.admins.map(uuid => members.find(member => member.uuid === uuid)?.display_name || uuid).join(", ")}` : undefined} end={plural(team.members.length, "member")} />)}</Box> : <p className={styles.quiet}>No teams yet.</p>}
            </Section>
            <Section title="Members" text="Owners and admins manage every connection of the organization." action={<ButtonLink size="xs" variant="soft" href={appConfig.links.organizations}>Change in Silicon Organizations</ButtonLink>}>
              <Box>{members.map(member => <Row key={member.uuid} title={<Who account={member} />} end={(member.owner || member.admin) && <Badge tone="info">{member.owner ? "Owner" : "Admin"}</Badge>} />)}</Box>
            </Section>
          </>
        )}
      </Loaded>
    </>
  );
}
