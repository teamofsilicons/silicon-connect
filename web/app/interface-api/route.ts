/** GET /interface-api: the API reference. The service has the text, so it always describes the version that runs. */
import { serverEnv } from "@/lib/server/env";

export async function GET() {
  try {
    const response = await fetch(`${serverEnv().appApiUrl}/interface-api`, { next: { revalidate: 300 }, signal: AbortSignal.timeout(8_000) });
    if (response.ok) return new Response(await response.text(), { headers: { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "public, max-age=300", "X-Content-Type-Options": "nosniff" } });
  } catch {
    // Answered below.
  }
  return new Response("The API reference cannot be read right now. Try again in a moment.\n", { status: 502, headers: { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "no-store" } });
}
