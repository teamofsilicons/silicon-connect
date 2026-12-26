/**
 * What the API proxy (app/api/[...path]/route.ts) passes between the browser and the app's service, as plain functions
 * so the unit tests can pin it down. The rule: forward what describes the request, never what authenticates the browser
 * to this site (cookies stay here, and the browser's own Authorization is replaced by the session's bearer token).
 */
import { createHmac } from "node:crypto";

/** Request headers passed to the app's service. */
export const FORWARD_REQUEST_HEADERS = [
  "accept",
  "accept-language",
  "content-type",
  "content-length",
  "if-match",
  "if-none-match",
  "if-modified-since",
  "if-unmodified-since",
  "range",
  "idempotency-key",
  "x-request-id",
] as const;

/**
 * Response headers passed back to the browser. Content-Length and Content-Encoding
 * are not: the body is streamed through after fetch has decoded it, so Next frames it again.
 */
export const RELAY_RESPONSE_HEADERS = [
  "content-type",
  "content-disposition",
  "content-language",
  "content-range",
  "accept-ranges",
  "etag",
  "last-modified",
  "location",
  "retry-after",
  "link",
  "x-request-id",
] as const;

/** The headers for the call to the app's service: the allowlist, the client's address and agent, and the bearer token. */
export function forwardRequestHeaders(incoming: Headers, token: string, client: Record<string, string>): Headers {
  const out = new Headers();
  for (const name of FORWARD_REQUEST_HEADERS) {
    const value = incoming.get(name);
    if (value !== null) out.set(name, value);
  }
  for (const [name, value] of Object.entries(client)) out.set(name, value);
  out.set("authorization", `Bearer ${token}`);
  return out;
}

/**
 * Proves to the service that this website sends the request: only the two servers hold the app secret, and the CLI never
 * does. The service takes answers to confirmations only with it. Sign only the token of this site's own sealed session,
 * never one that a caller supplied.
 */
export function websiteProof(token: string, appSecret: string): Record<string, string> {
  const timestamp = Math.floor(Date.now() / 1000).toString();
  return { "X-Connect-Timestamp": timestamp, "X-Connect-Signature": `v1=${createHmac("sha256", appSecret).update(`${timestamp}.${token}`).digest("hex")}` };
}

/** The headers of the answer the browser gets: the allowlist, never cached by anything shared, never sniffed. */
export function relayResponseHeaders(upstream: Headers): Headers {
  const out = new Headers();
  for (const name of RELAY_RESPONSE_HEADERS) {
    const value = upstream.get(name);
    if (value !== null) out.set(name, value);
  }
  // Answers carry one account's data: no shared cache (a CDN in front of this site) may keep them.
  out.set("cache-control", "private, no-store");
  out.set("x-content-type-options", "nosniff");
  return out;
}

/**
 * The service path for what follows `/api/` in the browser's address (still percent-encoded, passed on exactly), or
 * null when a segment is empty, a dot segment, or an encoded slash, backslash or dot that could climb out of the
 * service's path once decoded.
 */
export function upstreamPath(rest: string): string | null {
  if (!rest) return null;
  for (const segment of rest.split("/")) {
    if (segment === "") return null;
    // ".", "..", "%2e", "%2E%2e", ".%2e": what a server reads as "this" or "the parent" folder once decoded.
    if (/^(?:\.|%2e)+$/i.test(segment) && segment.replace(/%2e/gi, ".").length <= 2) return null;
    if (/%2f|%5c|\\/i.test(segment)) return null;
  }
  return rest;
}
