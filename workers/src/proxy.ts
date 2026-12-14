/**
 * `/api/x` is the index service's `/v1/x`. The Worker measures and computes
 * nothing: every figure the site shows comes from `depthmarkd` or, for the
 * level, straight from the rollup in the browser.
 */

import { countPreview, setting, type D1 } from "./limits.js";

const HEADERS = { "X-Content-Type-Options": "nosniff", "Referrer-Policy": "no-referrer" };

/** A JSON answer, not cached unless `cache` says otherwise. */
export const reply = (body: unknown, status = 200, cache = "no-store"): Response => Response.json(body, { status, headers: { ...HEADERS, "Cache-Control": cache } });
export const fail = (status: number, error: string): Response => reply({ error }, status);

/**
 * The reads the site makes, with how long an answer may be reused (seconds).
 * Five seconds for anything with a level in it: the rollup updates one
 * every eight. The category list changes a few times a year.
 */
const READS: [RegExp, number][] = [
  [/^\/api\/indices$/, 5],
  [/^\/api\/index\/[1-9]\d{0,3}(?:\/history)?$/, 5],
  [/^\/api\/token\/[1-9A-HJ-NP-Za-km-z]{32,44}$/, 5],
  [/^\/api\/categories$/, 3_600],
];

/** How long `path` may be cached, or null when it is not one of the service's reads. */
export function readTtl(path: string): number | null {
  return READS.find(([pattern]) => pattern.test(path))?.[1] ?? null;
}

/** `https://host/depthmark/v1/x` for `/x`; null when the Worker has no service configured. */
export function serviceUrl(base: string | undefined, path: string): string | null {
  return base ? `${base.replace(/\/+$/, "")}/v1${path}` : null;
}

/** A read from the service, passed on as it answered. Only a success is cacheable. */
export async function read(base: string | undefined, path: string, ttl: number): Promise<Response> {
  const url = serviceUrl(base, path.slice("/api".length));
  if (!url) return fail(503, "The index service is not configured.");
  const upstream = await fetch(url, { headers: { accept: "application/json" }, signal: AbortSignal.timeout(10_000) }).catch(() => null);
  if (!upstream) return fail(502, "The index service did not answer. Try again shortly.");
  return new Response(upstream.body, {
    status: upstream.status,
    headers: { ...HEADERS, "Content-Type": "application/json", "Cache-Control": upstream.ok ? `public, max-age=${ttl}` : "no-store" },
  });
}

/** Whether a POST comes from one of the site's own pages. A request without an `Origin` is not a browser's. */
export function sameOrigin(request: Request): boolean {
  const from = request.headers.get("origin");
  return !from || from === new URL(request.url).origin;
}

/** The body as text, or null once it is longer than `limit` bytes. Nothing beyond the limit is kept. */
export async function bodyText(request: Request, limit: number): Promise<string | null> {
  if (!request.body) return "";
  const kept = new Uint8Array(limit);
  let size = 0;
  const reader = request.body.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (size + value.length > limit) {
      await reader.cancel().catch(() => undefined);
      return null;
    }
    kept.set(value, size);
    size += value.length;
  }
  return new TextDecoder().decode(kept.subarray(0, size));
}

export interface PreviewEnv {
  DB?: D1;
  DEPTHMARK_API_URL?: string;
  /** Secret, shared with the service: previews spend its CoinGecko budget, so it runs them for the Worker only. */
  SERVICE_TOKEN?: string;
  PREVIEWS_PER_HOUR_PER_IP?: string;
}

const MAX_BODY = 16_384;
/** `MAX_RULE_LEN` of the program: a longer rule could never be published. */
const MAX_RULE = 510;

/**
 * A rule nobody has published yet, measured once by the service. Open to
 * anyone, without a login, a few times an hour per client (`client` is
 * `clientKey` of the caller's address).
 */
export async function preview(request: Request, env: PreviewEnv, client: string): Promise<Response> {
  if (!sameOrigin(request)) return fail(403, "Use the preview on this site.");
  const url = serviceUrl(env.DEPTHMARK_API_URL, "/preview");
  if (!env.DB || !env.SERVICE_TOKEN || !url) return fail(503, "Previews are not open yet.");
  if (request.headers.get("content-type")?.split(";")[0].trim().toLowerCase() !== "application/json") return fail(415, "Send a JSON rule.");
  const text = await bodyText(request, MAX_BODY);
  if (text === null) return fail(413, "Rule too large.");
  let rule: string;
  try {
    const value = (JSON.parse(text) as { rule?: unknown }).rule;
    rule = typeof value === "string" ? value : JSON.stringify(value);
    const parsed: unknown = JSON.parse(rule);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed) || new TextEncoder().encode(rule).length > MAX_RULE) throw new Error("not a rule");
  } catch {
    return fail(422, `Send one rule as JSON within ${MAX_RULE} bytes.`);
  }
  const allowed = setting(env.PREVIEWS_PER_HOUR_PER_IP, 12);
  if ((await countPreview(env.DB, client, Math.floor(Date.now() / 1000))) > allowed) return fail(429, `Preview limit reached: ${allowed} an hour. Try again next hour.`);
  const upstream = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${env.SERVICE_TOKEN}` },
    body: JSON.stringify({ rule }),
  }).catch(() => null);
  if (!upstream) return fail(502, "The index service did not answer. Try again shortly.");
  return new Response(upstream.body, { status: upstream.status, headers: { ...HEADERS, "Content-Type": "application/json", "Cache-Control": "no-store" } });
}
