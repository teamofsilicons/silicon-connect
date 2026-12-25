"use client";
/** Choosing who: people you know, a full id, and the teams and organizations you can give access to. */
import { useEffect, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Combobox } from "@teamofsilicons/silicon-ui/combobox";
import { connect, type AccountRef } from "@/lib/connect";
import { nameOf } from "./ui";

const FULL_ID = /^((c|si):[a-z0-9_-]{3,30}(\.[a-z0-9_-]{3,30})?|[a-f0-9-]{36})$/i;

export function PersonPicker({ label, description, value, onChange, kind, groups }: {
  label: string; description?: string; value: string; onChange: (id: string) => void; kind?: "silicon"; groups?: boolean;
}) {
  const [typed, setTyped] = useState("");
  const [asked, setAsked] = useState("");
  useEffect(() => { const timer = setTimeout(() => setAsked(typed.trim()), 300); return () => clearTimeout(timer); }, [typed]);
  const people = useQuery({ queryKey: ["people"], queryFn: connect.people });
  const work = useQuery({ queryKey: ["work"], queryFn: connect.work, enabled: groups === true });
  const exact = useQuery({ queryKey: ["person", asked], queryFn: () => connect.resolve(asked), enabled: FULL_ID.test(asked), retry: false });
  const known = [...(people.data?.items ?? []), ...(exact.data ? [exact.data] : [])]
    .filter((person, index, all) => (!kind || person.kind === kind) && all.findIndex(other => other.uuid === person.uuid) === index);
  const options = [
    ...(groups ? (work.data?.share_targets ?? []).map(target => ({ value: `${target.type}:${target.id}`, label: `${target.name} (${target.type})`, keywords: [target.id] })) : []),
    ...known.map((person: AccountRef) => ({ value: person.id || person.uuid, label: person.id ? `${nameOf(person)} (${person.id})` : nameOf(person), keywords: [person.uuid] })),
  ];
  return (
    <Combobox
      label={label}
      description={description}
      placeholder={kind ? "si:scout" : groups ? "A name, c:ada, si:scout or a team" : "A name, c:ada or si:scout"}
      options={options}
      value={value}
      onValueChange={onChange}
      onInput={(event: FormEvent<HTMLInputElement>) => setTyped(event.currentTarget.value)}
      emptyMessage={exact.isFetching ? "Looking…" : exact.error ? exact.error.message : "Type the whole id, such as c:ada or si:scout."}
    />
  );
}
