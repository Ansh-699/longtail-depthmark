/**
 * The site's pages. The Next.js build is captured once as six shells
 * (`deploy/cloudflare/frontend.py`): each holds layout and loading state
 * only, and the browser fills it from same-origin `/api` and from the two
 * RPC endpoints the policy below names. One shell serves every index and
 * one every token; the URL selects what the page loads.
 */

/** The `ASSETS` binding: the captured shells and the build's static files. */
export interface Assets {
  fetch(request: Request): Promise<Response>;
}

/**
 * Scripts and styles are the build's own; the browser may talk to this
 * host, to Solana devnet (the IndexSpec, the registry, sending nothing)
 * and to the MagicBlock rollup (the level), and to nothing else.
 */
export const PAGE_POLICY =
  "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self' https://api.devnet.solana.com https://devnet-as.magicblock.app; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

const STATIC = /^\/_next\/static\/[\w.\/\[\]-]+\.(js|css|woff2)$/;
// `/i/7` or `/i/ai-agents-7`: the id is the digits at the end (`idOf` in the app).
const INDEX = /^\/i\/(?:[a-z0-9-]{0,64}-)?[1-9]\d{0,3}$/;
const TOKEN = /^\/token\/[1-9A-HJ-NP-Za-km-z]{32,44}$/;

/** The captured shell for a page path, or null when the site has no such page. */
export function shellOf(path: string): string | null {
  if (path === "/") return "/index";
  if (path === "/create" || path === "/methodology" || path === "/docs") return path;
  if (INDEX.test(path)) return "/sector";
  if (TOKEN.test(path)) return "/token";
  return null;
}

/** A page shell or a static file of the build; null for a path that is neither. */
export async function page(request: Request, assets: Assets, path: string): Promise<Response | null> {
  if (path === "/favicon.ico") return new Response(null, { status: 204 });
  const url = new URL(request.url);
  const asset = STATIC.test(path) || path === "/icon.svg";
  const rsc = request.headers.get("RSC") === "1" || url.searchParams.has("_rsc");
  let file = path;
  if (!asset) {
    const shell = shellOf(path);
    if (!shell) return null;
    file = shell + (rsc ? ".rsc" : ".html");
  }
  url.pathname = file.split("/").map(encodeURIComponent).join("/");
  url.search = "";
  const found = await assets.fetch(new Request(url, { method: request.method, headers: request.headers }));
  const headers = new Headers(found.headers);
  headers.set("Content-Security-Policy", PAGE_POLICY);
  headers.set("X-Content-Type-Options", "nosniff");
  headers.set("Referrer-Policy", "no-referrer");
  if (!asset) {
    headers.set("Content-Type", (rsc ? "text/x-component" : "text/html") + "; charset=utf-8");
    headers.set("Cache-Control", "no-store, no-transform");
    headers.append("Vary", "RSC, Next-Router-State-Tree, Next-Router-Prefetch, Next-Router-Segment-Prefetch");
  }
  return new Response(found.body, { status: found.status, headers });
}
