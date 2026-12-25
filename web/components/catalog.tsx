"use client";
/** The catalog's search, groups and cards: the public page and the signed-in one. */
import { useDeferredValue, useState, type ReactNode } from "react";
import { Button } from "@teamofsilicons/silicon-ui/button";
import { ChipGroup } from "@teamofsilicons/silicon-ui/chip-group";
import { EmptyState } from "@teamofsilicons/silicon-ui/empty-state";
import { SearchField } from "@teamofsilicons/silicon-ui/search-field";
import { SiliconLink } from "@teamofsilicons/silicon-ui/provider";
import type { CatalogItem } from "@/lib/catalog-item";
import { plural } from "@/lib/format";
import { ServiceTile } from "./brand";
import styles from "./catalog.module.css";

const PAGE = 48;

function Cards({ items, base }: { items: CatalogItem[]; base: string }) {
  return (
    <ul role="list" className={styles.grid}>
      {items.map(item => (
        <li key={item.id}>
          <SiliconLink href={item.href ?? base + encodeURIComponent(item.id)} className={styles.item}>
            <ServiceTile name={item.name} service={item.featured ? item.name : ""} />
            <span className={styles.name}>{item.name}</span>
            <p>{item.description || "No description."}</p>
            {item.note && <span className={styles.meta}>{item.note}</span>}
            {item.owner && <span className={styles.meta}>{item.source === "personal" ? "Shared by" : "Published by"} {item.owner}</span>}
          </SiliconLink>
        </li>
      ))}
    </ul>
  );
}

export function CatalogBrowser({ entries, base, before }: { entries: CatalogItem[]; base: string; before?: ReactNode }) {
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("");
  const [shown, setShown] = useState(PAGE);
  const words = useDeferredValue(query).toLowerCase().split(/\s+/).filter(Boolean);
  const featured = entries.filter(entry => entry.featured);
  const categories = [...new Set(featured.map(entry => entry.category))];
  const found = entries.filter(entry =>
    (!category || entry.category === category) && words.every(word => `${entry.name} ${entry.description} ${entry.category}`.toLowerCase().includes(word)));
  const searching = words.length > 0 || category !== "";
  const groups = searching
    ? [{ title: plural(found.length, "result"), items: found }]
    : [
        { title: "Yours and shared with you", items: found.filter(entry => entry.source === "personal") },
        { title: "Services", items: featured },
        { title: "Published by Carbons and Silicons", items: found.filter(entry => entry.source === "public") },
        { title: "From the community", items: found.filter(entry => entry.source === "community" && !entry.featured) },
      ];
  return (
    <>
      <div className={styles.tools}>
        <SearchField label="Search the catalog" hideLabel placeholder="Search by name or what it does" value={query} onValueChange={value => { setQuery(value); setShown(PAGE); }} />
        <ChipGroup label="Category" options={categories.map(name => ({ value: name, label: name }))} value={category ? [category] : []} onValueChange={([value = ""]) => { setCategory(value); setShown(PAGE); }} />
      </div>
      {!searching && before}
      {groups.filter(group => group.items.length > 0).map(group => (
        <section key={group.title} aria-label={group.title}>
          <h2 className={styles.group} role={searching ? "status" : undefined}>{group.title}</h2>
          <Cards base={base} items={group.items.slice(0, shown)} />
          {group.items.length > shown && <div className={styles.more}><Button variant="secondary" size="sm" onClick={() => setShown(shown + 4 * PAGE)}>Show more</Button></div>}
        </section>
      ))}
      {searching && found.length === 0 && <EmptyState title="Nothing matches" description="Try a shorter word, or add the server yourself with its address." action={<Button variant="secondary" size="sm" onClick={() => { setQuery(""); setCategory(""); }}>Clear the search</Button>} />}
    </>
  );
}
