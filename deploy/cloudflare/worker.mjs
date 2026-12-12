import wasm from "./target/wasm32-unknown-unknown/release/depthmark_preview.wasm";
import sample from "./sample.json";

const policy = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'none'; form-action 'self'";

async function preview(request, origin) {
  const fail = (status, error) => Response.json({ error }, { status });
  const from = request.headers.get("origin");
  if (from && from !== origin) return fail(403, "Use the preview on this site.");
  if (request.headers.get("content-type")?.split(";")[0].trim().toLowerCase() !== "application/json")
    return fail(415, "Send a JSON rule.");
  if (!request.body) return fail(400, "Missing rule.");
  // One instance per request. No preview, allocation or rule survives the call.
  const { memory, input, preview } = new WebAssembly.Instance(wasm).exports;
  const ptr = input();
  const bytes = new Uint8Array(memory.buffer, ptr, 16384);
  let size = 0;
  for await (const part of request.body) {
    if (size + part.length > bytes.length) return fail(413, "Rule too large.");
    bytes.set(part, size);
    size += part.length;
  }
  const result = preview(ptr, size);
  const output = new Uint8Array(memory.buffer, Number(result & 0xffffffffn), Number(result >> 32n));
  const data = JSON.parse(new TextDecoder().decode(output));
  return Response.json(data, { status: data.error ? 422 : 200, headers: {"Cache-Control": "no-store, no-transform"} });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    let path;
    try {
      path = decodeURIComponent(url.pathname).replace(/\/$/, "") || "/";
    } catch {
      return new Response(null, {status: 400});
    }
    if (path === "/api/preview" && request.method === "POST") return preview(request, url.origin);
    if (!["GET", "HEAD"].includes(request.method)) return new Response(null, {status: 405, headers: {Allow: "GET, HEAD"}});
    if (Object.hasOwn(sample, path)) return Response.json(sample[path]);
    if (path === "/favicon.ico") return new Response(null, {status: 204});
    const asset = /^\/_next\/static\/[\w.\/\[\]-]+\.(js|css|woff2)$/.test(path) || path === "/icon.svg";
    const rsc = !asset && (request.headers.get("RSC") === "1" || url.searchParams.has("_rsc"));
    if (!asset) {
      if (!/^\/(create|methodology|i\/[\w-]+|embed\/[123]|token\/[a-zA-Z0-9]+)?$/.test(path))
        return new Response(null, {status: 404});
      if (path.startsWith("/token/") && url.searchParams.has("index")) {
        const indices = url.searchParams.getAll("index");
        if (indices.length !== 1 || !/^[123]$/.test(indices[0])) return new Response(null, {status: 404});
        path = "/by-index/" + indices[0] + path;
      }
      path = (path === "/" ? "/index" : path) + (rsc ? ".rsc" : ".html");
    }
    url.pathname = path.split("/").map(encodeURIComponent).join("/");
    url.search = "";
    const file = await env.ASSETS.fetch(new Request(url, request));
    if (!file.ok && file.status !== 304) return file;
    const headers = new Headers(file.headers);
    headers.set("Content-Security-Policy", policy + (path.startsWith("/embed/") ? "" : "; frame-ancestors 'none'"));
    headers.set("X-Content-Type-Options", "nosniff");
    headers.set("Referrer-Policy", "no-referrer");
    if (!asset) {
      headers.set("Content-Type", (rsc ? "text/x-component" : "text/html") + "; charset=utf-8");
      headers.set("Cache-Control", "no-store, no-transform");
      headers.append("Vary", "RSC, Next-Router-State-Tree, Next-Router-Prefetch, Next-Router-Segment-Prefetch");
    }
    return new Response(file.body, {status: file.status, headers});
  }
};
