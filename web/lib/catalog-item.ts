import type { Entry, Service } from "./connect";

export type CatalogItem = Pick<Entry, "id" | "name" | "description" | "category" | "source" | "featured"> & { owner?: string; /** Where its card leads, when not to its entry. */ href?: string; note?: string };

export const serviceItem = ({ slug, name, description, category, ready }: Service): CatalogItem => ({
  id: slug, name, description, category, source: "public", featured: true, href: `/services/${encodeURIComponent(slug)}`, note: ready ? undefined : "Not ready yet: ask for it",
});

/** What a card needs, so the page does not carry the rest. */
export const catalogItem = ({ id, name, description, category, source, featured, owner }: Entry): CatalogItem => ({
  id, name, category, source, featured, owner: owner?.display_name,
  description: description.length > 160 ? `${description.slice(0, 159).trimEnd()}…` : description,
});
