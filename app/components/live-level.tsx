"use client";
/**
 * The level, read straight from the rollup every two seconds: the level
 * page is a public account and `readLevel` applies the same checks the
 * reader crate gives a program. Its address ends with the nonce the
 * program's payer keeps for it, read once. Falls back to what the server
 * rendered when no rollup endpoint is configured.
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
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    const url = process.env.NEXT_PUBLIC_ER_RPC_URL;
    const program = process.env.NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID;
    if (!url || !program) return;
    const rpc = createSolanaRpc(url);
    let stopped = false;
    // The page's address, once the payer names it.
    let levels: Address | null = null;
    const tick = async () => {
      try {
        if (!levels) {
          const [payer] = await fetchAccounts(rpc, [await payerPda(address(program))]);
          const nonce = payer && decodePayer(payer.data).levels[pageOf(id)];
          if (stopped || !nonce) return;
          levels = await levelPagePda(address(program), id, nonce);
        }
        const [page] = await fetchAccounts(rpc, [levels]);
        if (stopped || !page) return;
        // The age and confidence limits are the page's to show, not to hide: read with wide ones.
        const read = readLevel(decodeLevelBoard(page.data), id, Date.now() / 1000, 86_400, 10_000);
        const slot = read.level;
        if (!slot) return;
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
      } finally {
        setNow(Date.now() / 1000);
      }
    };
    void tick();
    const timer = setInterval(tick, 2_000);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  }, [id]);

  if (!view) return <p className="muted">No level published yet.</p>;
  const stale = now - view.publishTime > 60;
  return (
    <div className="level" aria-live="polite">
      <strong>{printLevel(view.level)}</strong>
      <span className="muted"> cap-weighted {printLevel(view.capLevel)}</span>
      <span className="chip">gap {signedPct(view.level / view.capLevel - 1)}</span>
      <span className="chip">±{(view.confBps / 100).toFixed(2)}%</span>
      {view.state !== "live" && <span className="badge warn">{view.state}</span>}
      {stale && <span className="badge warn">stale</span>}
      <span className="muted">
        {" "}
        {view.live} of {view.n} prices fresh, oldest {ago(view.publishTime, now)} ago
      </span>
    </div>
  );
}
