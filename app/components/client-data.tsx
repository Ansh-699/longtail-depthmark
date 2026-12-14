"use client";
/**
 * The hosted pages. One cached shell serves every index and token; its URL
 * selects what to load from the service's read API at same-origin `/api`,
 * again every 30 s while the tab is visible. A failed refresh keeps the
 * last answer on screen and says so. The level on an index page does not
 * pass through here: `LiveLevel` reads it from the rollup.
 */
import { useEffect, useState } from "react";
import { idOf, thinnest, tokenIn, type IndexView, type Summary, type TokenContext } from "../lib/api";
import type { Point } from "../lib/chart";
import { nextPass, utcTime } from "../lib/format";
import { Attribution } from "./attribution";
import { Overview } from "./overview";
import { Sector } from "./sector";
import { TokenDetail } from "./token-detail";

type Feed = { indices: Summary[]; views: IndexView[] } | { index: IndexView } | { token: TokenContext };

const REFRESH_MS = 30_000;
class Missing extends Error {}

async function read<T>(path: string): Promise<T> {
  const response = await fetch("/api/" + path, { cache: "no-store", signal: AbortSignal.timeout(25_000) });
  if (response.status === 404) throw new Missing();
  if (!response.ok) throw new Error(String(response.status));
  return await response.json() as T;
}

async function indexView(id: number): Promise<IndexView> {
  const { index } = await read<{ index: IndexView }>("index/" + id);
  if (!index || index.id !== id) throw new Missing();
  // A view without its backtest: ask the history route. The chart is not worth failing the page for.
  if (!Array.isArray(index.history)) {
    index.history = (await read<{ points?: Point[] }>(`index/${id}/history`).catch(() => null))?.points ?? [];
  }
  return index;
}

async function load(): Promise<Feed> {
  const [, route, key] = location.pathname.split("/");
  if (route === "i") {
    const id = idOf(key ?? "");
    if (id === null) throw new Missing();
    return { index: await indexView(id) };
  }
  if (route === "token") {
    const mint = decodeURIComponent(key ?? "");
    const from = new URLSearchParams(location.search).getAll("index");
    // A link from an index keeps that index's own measurement of the token.
    if (from.length) {
      const found = from.length === 1 && /^[1-9]\d{0,3}$/.test(from[0]) ? tokenIn(await indexView(Number(from[0])), mint) : null;
      if (!found) throw new Missing();
      return { token: found };
    }
    return { token: await read<TokenContext>("token/" + encodeURIComponent(mint)) };
  }
  const { indices } = await read<{ indices: Summary[] }>("indices");
  // One index failing to load leaves the others and the table.
  const views = await Promise.all(thinnest(indices).map((row) => indexView(row.id).catch(() => null)));
  return { indices, views: views.filter((view) => view !== null) };
}

/** When the depth on screen was measured, and whether it will be measured again. */
function measurement(data: Feed): { asOf: number | null; repeats: boolean } {
  if ("token" in data) return { asOf: data.token.asOf ?? null, repeats: data.token.pinned === true };
  if ("index" in data) return { asOf: data.index.snapshot?.asOf ?? null, repeats: data.index.pinned !== false && data.index.served !== false };
  // The oldest of the indices the service measures on a schedule: every figure on the page is at least this fresh.
  const times = (rows: Summary[]) => rows.flatMap((row) => typeof row.asOf === "number" ? [row.asOf] : []);
  const served = data.indices.filter((row) => row.served !== false);
  const scheduled = times(served.filter((row) => row.pinned !== false));
  const known = scheduled.length ? scheduled : times(served);
  const shown = known.length ? known : data.views.flatMap((view) => view.snapshot ? [view.snapshot.asOf] : []);
  return { asOf: shown.length ? Math.min(...shown) : null, repeats: scheduled.length > 0 };
}

export function ClientData() {
  const [data, setData] = useState<Feed | null>(null);
  const [failure, setFailure] = useState("");
  // The clock the header line is written against, and when the data on screen arrived.
  const [now, setNow] = useState(0);
  const [loadedAt, setLoadedAt] = useState(0);
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    let stopped = false, loading = false, initial = true;
    async function refresh() {
      if (loading) return;
      loading = true;
      try {
        const feed = await load();
        if (stopped) return;
        setData(feed);
        setFailure("");
        setNow(Date.now() / 1000);
        setLoadedAt(Date.now() / 1000);
        if (initial && location.hash === "#sectors") requestAnimationFrame(() => document.getElementById("sectors")?.scrollIntoView());
        initial = false;
      } catch (error) {
        if (stopped) return;
        if (error instanceof Missing) setData(null);
        setNow(Date.now() / 1000);
        setFailure(error instanceof Missing ? "This token or index is unavailable." : "The Depthmark service did not answer.");
      } finally { loading = false; }
    }
    void refresh();
    const timer = setInterval(() => { if (!document.hidden) void refresh(); }, REFRESH_MS);
    const resume = () => { if (!document.hidden) void refresh(); };
    document.addEventListener("visibilitychange", resume);
    return () => {
      stopped = true;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", resume);
    };
  }, [retry]);
  if (!data) return <section>
    <p role="status" className="muted">{failure || "Loading indices from the Depthmark service…"}</p>
    {failure && <button className="secondary" onClick={() => { setFailure(""); setRetry(n => n + 1); }}>Retry</button>}
    {failure && <p className="muted"><a href="/">Browse all indices</a></p>}
    <Attribution />
  </section>;
  const { asOf, repeats } = measurement(data);
  return <>
    <p className="muted measured">
      {asOf === null ? "Depth measurement pending" : <>
        Depth measured <time dateTime={new Date(asOf * 1000).toISOString()}>{utcTime(asOf, now)}</time> · CoinGecko{repeats && ` · ${nextPass(asOf, now)}`}
      </>}
      {" · "}<a href="/methodology">How depth is estimated</a>
      {failure && <span role="status"> · {failure} Showing its answer of {utcTime(loadedAt, now)}; retrying every 30 s.</span>}
    </p>
    {"indices" in data ? <Overview rows={data.indices} views={data.views} />
      : "index" in data ? <Sector view={data.index} weekly={null} /> : <TokenDetail found={data.token} />}
  </>;
}
