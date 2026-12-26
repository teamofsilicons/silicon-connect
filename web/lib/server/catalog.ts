/** The public catalog for the server-rendered pages. It needs no sign-in, and a missing service is an empty list. */
import "server-only";
import type { Discovery, Entry, Service } from "../connect";
import { serverEnv } from "./env";

async function read<T>(path: string): Promise<{ status: number; data: T | null }> {
  try {
    const response = await fetch(`${serverEnv().appApiUrl}/api/v1${path}`, { next: { revalidate: 300 }, signal: AbortSignal.timeout(8_000) });
    return { status: response.status, data: response.ok ? ((await response.json()) as { data: T }).data : null };
  } catch {
    return { status: 0, data: null };
  }
}
/** The return address an OAuth app of somebody's own needs; null while the service cannot say it. */
export const callbackAddress = async () => (await read<Discovery>("/discovery")).data?.callback_url ?? null;
export const publicServices = () => read<Service[]>("/services");
export const publicCatalog = () => read<Entry[]>("/catalog");
export const publicEntry = (id: string) => read<Entry>(`/catalog/${encodeURIComponent(id)}`);
