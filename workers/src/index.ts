/**
 * The Worker `longtail-depthmark`: the site's page shells, a proxy to the
 * index service's read API, and the relay that pays for a visitor's
 * `CreateIndex`. It computes no market figure itself.
 *
 * | Route | |
 * | --- | --- |
 * | `GET /`, `/create`, `/methodology`, `/docs`, `/i/<slug>-<id>`, `/token/<mint>` | a captured page shell |
 * | `GET /api/indices`, `/api/index/{id}`, `/api/index/{id}/history`, `/api/token/{mint}`, `/api/categories` | the service's `/v1/...` |
 * | `POST /api/preview` | the service's preview, a few an hour per client |
 * | `POST /api/relay` | a creator's signed `CreateIndex`; the relayer co-signs and sends it |
 * | `GET /api/relay` | who sponsors, what it holds and how many publishes are left today |
 *
 * Without the D1 database or the relayer's key the two relay routes and
 * the preview answer 503 and everything else works: the site is then
 * read-only.
 */
import { clientKey } from "./limits.js";
import { page, type Assets } from "./pages.js";
import { fail, preview, read, readTtl, type PreviewEnv } from "./proxy.js";
import { relay, sponsorStatus, type SponsorEnv } from "./sponsor.js";

/**
 * `DB` (D1) and the secrets `SERVICE_TOKEN` and `RELAYER_KEYPAIR_JSON` are
 * optional: see above. `DEPTHMARK_API_URL` is the index service, e.g.
 * `https://api.ansht.in/depthmark`.
 */
export interface Env extends PreviewEnv, SponsorEnv {
  ASSETS: Assets;
}

const READ_METHODS = ["GET", "HEAD"];

async function api(request: Request, env: Env, path: string): Promise<Response> {
  const ttl = readTtl(path);
  if (ttl !== null) return READ_METHODS.includes(request.method) ? read(env.DEPTHMARK_API_URL, path, ttl) : fail(405, "This route is read with GET.");
  if (path === "/api/preview") return request.method === "POST" ? preview(request, env, clientKey(request.headers.get("cf-connecting-ip"))) : fail(405, "Send the rule with POST.");
  if (path === "/api/relay") {
    if (request.method === "POST") return relay(request, env);
    return READ_METHODS.includes(request.method) ? sponsorStatus(env) : fail(405, "Publish with POST.");
  }
  return fail(404, "Unknown resource.");
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    let path: string;
    try {
      path = decodeURIComponent(new URL(request.url).pathname).replace(/\/$/, "") || "/";
    } catch {
      return fail(400, "Invalid path.");
    }
    if (path === "/api" || path.startsWith("/api/")) {
      try {
        return await api(request, env, path);
      } catch {
        return fail(503, "The request could not be completed. Try again shortly.");
      }
    }
    if (!READ_METHODS.includes(request.method)) return fail(405, "Pages are read with GET.");
    return (await page(request, env.ASSETS, path)) ?? fail(404, "Page unavailable.");
  },
};
