"use client";
import { useEffect, useState } from "react";
import { idOf, type IndexView, type Summary, type TokenContext } from "../lib/api";
import { Attribution } from "./attribution";
import { Overview } from "./overview";
import { Sector } from "./sector";
import { TokenDetail } from "./token-detail";

type Feed = { asOf: number } & ({ indices: Summary[]; views: IndexView[] } | { index: IndexView } | TokenContext);

// The same cached shell serves every sector and token. Only its URL selects the measurement.
export function Market() {
  const [data, setData] = useState<Feed | null>(null);
  const [failure, setFailure] = useState("");
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    const [, route, key] = location.pathname.split("/");
    const path = route === "i" ? "index/" + idOf(key) : route === "token" ? "token/" + key + location.search : "indices";
    let stopped = false, loading = false, initial = true;
    let expiry: ReturnType<typeof setTimeout>;
    const unavailable = (reason: string) => {
      setData(null);
      setFailure(reason);
    };
    async function refresh() {
      if (loading) return;
      loading = true;
      try {
        const response = await fetch("/api/" + path, { cache: "no-store", signal: AbortSignal.timeout(25000) });
        if (stopped) return;
        if (response.status === 404) return unavailable("This token or index is unavailable.");
        if (!response.ok) throw Error();
        const feed: Feed = await response.json();
        if (stopped) return;
        const remaining = (feed.asOf + 900) * 1000 - Date.now();
        if (!(remaining > 0 && remaining <= 960000)) throw Error();
        clearTimeout(expiry);
        expiry = setTimeout(() => unavailable("This measurement has expired."), remaining);
        setData(feed);
        setFailure("");
        if (initial && location.hash === "#sectors") requestAnimationFrame(() => document.getElementById("sectors")?.scrollIntoView());
        initial = false;
      } catch {
        if (!stopped) unavailable("Fresh market data is unavailable.");
      } finally { loading = false; }
    }
    void refresh();
    const timer = setInterval(() => { if (!document.hidden) void refresh(); }, 180000);
    const resume = () => { if (!document.hidden) void refresh(); };
    document.addEventListener("visibilitychange", resume);
    return () => {
      stopped = true;
      clearInterval(timer);
      clearTimeout(expiry);
      document.removeEventListener("visibilitychange", resume);
    };
  }, [retry]);
  if (!data) return <section>
    <p role="status" className="muted">{failure || "Checking token prices and pool reserves…"}</p>
    {failure && <button className="secondary" onClick={() => { setFailure(""); setRetry(n => n + 1); }}>Retry</button>}
    <Attribution />
  </section>;
  const timestamp = new Date(data.asOf * 1000).toISOString();
  return <>
    <p className="muted market-time">CoinGecko · <time dateTime={timestamp}>{timestamp.slice(11, 19)} UTC</time> · <a href="/methodology">Reserve estimates</a></p>
    {"indices" in data ? <Overview rows={data.indices} views={data.views.filter(v => v.status === "active")} />
      : "index" in data ? <Sector view={data.index} weekly={null} /> : <TokenDetail found={data} />}
  </>;
}
