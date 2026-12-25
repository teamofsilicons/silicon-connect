import type { Entry } from "./connect";

export type CatalogItem = Pick<Entry, "id" | "name" | "description" | "category" | "source" | "featured"> & { owner?: string };

/** What a card needs, so the page does not carry the rest. */
export const catalogItem = ({ id, name, description, category, source, featured, owner }: Entry): CatalogItem => ({
  id, name, category, source, featured, owner: owner?.display_name,
  description: description.length > 160 ? `${description.slice(0, 159).trimEnd()}…` : description,
});
