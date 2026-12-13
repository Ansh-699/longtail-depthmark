"use client";
/**
 * The level, read straight from the rollup every two seconds: the level
 * page is a public account and `readLevel` applies the same checks the
 * reader crate gives a program. Its address ends with the nonce the
 * program's payer keeps for it. Re-read the nonce after a missing page.
 * Without a browser rollup endpoint use the same-origin read API instead.
 */
import { address, createSolanaRpc, type Address } from "@solana/kit";
import { useEffect, useState } from "react";
import { fetchAccounts } from "rollup-kit-web";

import { decodeLevelBoard, decodePayer, levelBadge, levelPagePda, pageOf, payerPda, readLevel, LEVEL_SCALE } from "../../clients/depthmark/src/index.js";
import type { LevelView } from "../lib/api";
import { ago, level as printLevel, signedPct } from "../lib/format";

const points = (atoms: bigint) => Number(atoms) / Number(LEVEL_SCALE);

export function LiveLevel({ id, initial }: { id: number; initial: LevelView | null }) {
  const [view, setView] = useState(initial);
  const [now, setNow] = useState<number | null>(null);
  useEffect(() => {
    const url = process.env.NEXT_PUBLIC_ER_RPC_URL;
    const program = process.env.NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID;
    if (process.env.NEXT_PUBLIC_DEMO === "1") return;
    const rpc = url && program ? createSolanaRpc(url) : null;
    // A stalled request must not stop the age indicator or hold a stale level on screen.
    const refreshAge = () => setNow(Date.now() / 1000);
    refreshAge();
    const clock = setInterval(refreshAge, 5_000);
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    // The page's address, once the payer names it.
    let levels: Address | null = null;
    const tick = async () => {
      try {
        if (!rpc || !program) {
          const response = await fetch(`/api/index/${id}`, { cache: "no-store" });
          if (response.ok) {
            const { index } = await response.json();
            if (!stopped && index?.id === id) setView(index.level);
          }
          return;
        }
        if (!levels) {
          const [payer] = await fetchAccounts(rpc, [await payerPda(address(program))]);
          const nonce = payer?.owner === program && decodePayer(payer.data).levels[pageOf(id)];
          if (stopped) return;
          if (!nonce) {
            setView(null);
            return;
          }
          levels = await levelPagePda(address(program), id, nonce);
        }
        const [page] = await fetchAccounts(rpc, [levels]);
        if (stopped) return;
        if (page?.owner !== program) {
          levels = null;
          setView(null);
          return;
        }
        // The age and confidence limits are the page's to show, not to hide: read with wide ones.
        const read = readLevel(decodeLevelBoard(page.data), id, Date.now() / 1000, 86_400, 10_000);
        const slot = read.level;
        if (!slot || "refused" in read && read.refused === "Stale") {
          setView(null);
          return;
        }
        setView({
          level: points(slot.level),
          capLevel: points(slot.capLevel),
          ema: points(slot.emaLevel),
          confBps: slot.confBps,
          staleBps: slot.staleBps,
          live: slot.live,
          n: slot.n,
          state: levelBadge(slot),
          publishTime: Number(slot.publishTime),
          updatedAt: Number(slot.updatedAt),
          seq: Number(slot.seq),
        });
      } catch {
        // Keep the last level; the age line shows it getting old.
        levels = null;
      } finally {
        if (!stopped) {
          timer = setTimeout(tick, rpc ? 2_000 : 8_000);
        }
      }
    };
    void tick();
    return () => {
      stopped = true;
      clearTimeout(timer);
      clearInterval(clock);
    };
  }, [id]);

  if (process.env.NEXT_PUBLIC_MARKET_DATA === "1") {
    return initial && <div className="level" aria-live="polite">
      <strong>{printLevel(initial.level)}</strong>
      <span className="muted">cap-weighted {printLevel(initial.capLevel)}</span>
      <span className="chip">gap {signedPct(initial.level / initial.capLevel - 1)}</span>
      <span className="muted">Backtest close · {new Date(initial.publishTime * 1000).toISOString().slice(0, 10)} UTC</span>
    </div>;
  }
  if (!view || (now && now - view.publishTime >= 86_400)) return <p className="muted">Waiting for a current level.</p>;
  const stale = now && now - view.publishTime > 120;
  return (
    <div className="level" aria-live="polite">
      <strong>{printLevel(view.level)}</strong>
      <span className="muted"> cap-weighted {printLevel(view.capLevel)}</span>
      <span className="chip">gap {signedPct(view.level / view.capLevel - 1)}</span>
      <span className="chip" title={process.env.NEXT_PUBLIC_DEMO === "1"
        ? "Illustrative confidence for the sample data."
        : "Confidence weighted by sellable value. Stale prices widen the range."}>
        {process.env.NEXT_PUBLIC_DEMO === "1" ? "Sample confidence" : "Confidence"} ±{(view.confBps / 100).toFixed(2)}%
      </span>
      {view.state !== "live" && <span className="badge warn">{view.state}</span>}
      {stale && <span className="badge warn">stale</span>}
      <span className="muted">
        {" "}
        {process.env.NEXT_PUBLIC_DEMO === "1" ? "Sample closing level" : now && `${view.live} of ${view.n} fresh at update, oldest ${ago(view.publishTime, now)} ago`}
      </span>
    </div>
  );
}
