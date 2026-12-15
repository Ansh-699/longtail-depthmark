import { afterEach, describe, expect, it, vi } from "vitest";

import worker, { type Env } from "../src/index.js";
import { PAGE_POLICY, shellOf } from "../src/pages.js";
import { readTtl } from "../src/proxy.js";

const site = "https://depthmark.ansht.in";
const service = "https://api.example/depthmark";
const mint = "So11111111111111111111111111111111111111112";

/** The `ASSETS` binding: answers with the path it was asked for. */
const assets = { fetch: async (request: Request) => new Response(new URL(request.url).pathname, { headers: { "content-type": "application/octet-stream" } }) };
/** A deployment with no database and no secrets: the site before publishing exists. */
const readOnly = { ASSETS: assets, DEPTHMARK_API_URL: service + "/" } as Env;
const get = (path: string, init: RequestInit = {}, env: Env = readOnly) => worker.fetch(new Request(site + path, init), env);

afterEach(() => vi.unstubAllGlobals());

describe("page shells", () => {
  it("maps every page of the site to one of six shells", () => {
    expect(shellOf("/")).toBe("/index");
    expect(shellOf("/create")).toBe("/create");
    expect(shellOf("/methodology")).toBe("/methodology");
    expect(shellOf("/docs")).toBe("/docs");
    for (const path of ["/i/2", "/i/8191", "/i/solana-meme-coins-2", "/i/ai-agents-4", "/i/x-12"]) expect(shellOf(path), path).toBe("/sector");
    expect(shellOf("/token/" + mint)).toBe("/token");
    // No id at the end, an id of zero, a mint that is not base58, pages the site does not have.
    for (const path of ["/i", "/i/", "/i/ai-agents", "/i/0", "/i/ai-agents-0", "/i/2/extra", "/i/12345", "/token/abc", "/token/" + "0".repeat(40), "/embed/2", "/embed", "/sector", "/index", "/worker.mjs"]) {
      expect(shellOf(path), path).toBeNull();
    }
  });

  it("serves the shell, or its RSC payload, under the page policy", async () => {
    const html = await get("/i/solana-meme-coins-2?utm=1");
    expect(html.status).toBe(200);
    expect(await html.text()).toBe("/sector.html");
    expect(html.headers.get("content-type")).toBe("text/html; charset=utf-8");
    expect(html.headers.get("cache-control")).toBe("no-store, no-transform");
    expect(html.headers.get("content-security-policy")).toBe(PAGE_POLICY);
    expect(await (await get("/")).text()).toBe("/index.html");
    expect(await (await get("/create/")).text()).toBe("/create.html");
    expect(await (await get("/token/" + mint + "?index=2")).text()).toBe("/token.html");

    const rsc = await get("/methodology", { headers: { RSC: "1" } });
    expect(await rsc.text()).toBe("/methodology.rsc");
    expect(rsc.headers.get("content-type")).toBe("text/x-component; charset=utf-8");
    expect(await (await get("/?_rsc=abc")).text()).toBe("/index.rsc");

    const chunk = await get("/_next/static/chunks/app/i/[slug]/page-1.js");
    expect(await chunk.text()).toBe("/_next/static/chunks/app/i/%5Bslug%5D/page-1.js");
    expect(chunk.headers.get("content-security-policy")).toBe(PAGE_POLICY);
    expect(chunk.headers.get("cache-control")).toBeNull();
  });

  it("lets the browser reach this host and the two RPC endpoints, and nobody frame it", () => {
    expect(PAGE_POLICY).toBe(
      "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self' https://api.devnet.solana.com https://devnet-as.magicblock.app; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
    );
    expect(PAGE_POLICY).not.toMatch(/privy|walletconnect/i);
  });

  it("has no embed, no source files and no writes", async () => {
    for (const path of ["/embed/2", "/worker.mjs", "/wrangler.json", "/index.html", "/sector", "/_next/static/../worker.mjs"]) {
      const response = await get(path);
      expect(response.status, path).toBe(404);
      expect(await response.json()).toEqual({ error: "Page unavailable." });
    }
    expect((await get("/", { method: "POST" })).status).toBe(405);
    expect((await get("/%E0%A4%A")).status).toBe(400);
    expect((await get("/favicon.ico")).status).toBe(204);
  });
});

describe("a read-only deployment", () => {
  it("serves pages and reads, and says in a sentence that publishing and previews are closed", async () => {
    vi.stubGlobal("fetch", async (url: string) => Response.json({ url }));
    expect((await get("/")).status).toBe(200);
    expect((await get("/api/indices")).status).toBe(200);
    for (const [path, method, sentence] of [["/api/relay", "GET", "Publishing is not open yet."], ["/api/relay", "POST", "Publishing is not open yet."], ["/api/preview", "POST", "Previews are not open yet."]]) {
      const response = await get(path, { method, ...(method === "POST" ? { headers: { "content-type": "application/json" }, body: "{}" } : {}) });
      expect(response.status, `${method} ${path}`).toBe(503);
      expect(response.headers.get("cache-control")).toBe("no-store");
      expect(await response.json()).toEqual({ error: sentence });
    }
  });
});

describe("the read API", () => {
  it("is the service's /v1, cached for seconds", async () => {
    const asked: string[] = [];
    vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
      asked.push(url);
      // Reads are public: the Worker's token stays out of them.
      expect(new Headers(init.headers).has("authorization")).toBe(false);
      return Response.json({ url });
    });
    for (const [path, age] of [["/api/indices", 5], ["/api/index/2", 5], ["/api/index/2/history", 5], ["/api/token/" + mint, 5], ["/api/categories", 3600]] as const) {
      const response = await get(path + "?ignored=1");
      expect(response.status, path).toBe(200);
      expect(response.headers.get("cache-control")).toBe(`public, max-age=${age}`);
      expect(response.headers.get("content-type")).toBe("application/json");
      expect(await response.json()).toEqual({ url: service + "/v1" + path.slice(4) });
    }
    expect(asked).toHaveLength(5);
  });

  it("passes a refusal on uncached and says so when the service is away", async () => {
    vi.stubGlobal("fetch", async () => Response.json({ error: "no such index" }, { status: 404 }));
    const missing = await get("/api/index/9");
    expect(missing.status).toBe(404);
    expect(missing.headers.get("cache-control")).toBe("no-store");
    expect(await missing.json()).toEqual({ error: "no such index" });

    vi.stubGlobal("fetch", async () => { throw new TypeError("connection refused"); });
    const away = await get("/api/indices");
    expect(away.status).toBe(502);
    expect(await away.json()).toEqual({ error: "The index service did not answer. Try again shortly." });

    const unset = await get("/api/indices", {}, { ASSETS: assets } as Env);
    expect(unset.status).toBe(503);
  });

  it("proxies nothing else", async () => {
    vi.stubGlobal("fetch", async () => { throw new Error("must not be asked"); });
    for (const path of ["/api", "/api/index/0", "/api/index/abc", "/api/index/2/week", "/api/index/2/history/x", "/api/token/abc", "/api/note/2", "/api/status", "/api/admit", "/api/indices/../status"]) {
      expect(readTtl(path), path).toBeNull();
      expect((await get(path)).status, path).toBe(404);
    }
    expect((await get("/api/indices", { method: "POST" })).status).toBe(405);
    expect((await get("/api/index/2", { method: "DELETE" })).status).toBe(405);
  });
});
