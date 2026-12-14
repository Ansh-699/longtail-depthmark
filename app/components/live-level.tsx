"use client";
/**
 * The level, read by the browser straight from the rollup every two
 * seconds: the level page is a public account and `readLevel` applies the
 * same checks the reader crate gives a program. Its address ends with the
 * nonce the program's payer keeps for it. Re-read the nonce after a missing
 * page. A build without a rollup endpoint asks the service, which reads
 * the same account. The fixture demo has no chain and shows its sample.
 */
import { address, createSolanaRpc, type Address } from "@solana/kit";
import { useEffect, useState } from "react";
import { fetchAccounts } from "rollup-kit-web";

import { decodeLevelBoard, decodePayer, levelBadge, levelPagePda, pageOf, payerPda, readLevel, LEVEL_SCALE } from "../../clients/depthmark/src/index.js";
import type { Accounts, LevelView } from "../lib/api";
import { DEMO } from "../lib/mode";
import { ago, level as printLevel, onDevnet, onRollup, signedPct } from "../lib/format";

const points = (atoms: bigint) => Number(atoms) / Number(LEVEL_SCALE);

const ROLLUP = process.env.NEXT_PUBLIC_ER_RPC_URL;
const PROGRAM = process.env.NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID;
/** Whether this build's browser reads the rollup itself. */
const DIRECT = !!(ROLLUP && PROGRAM);

/** How long a price is taken as fresh where the service does not report the index's own limit: what indices 2, 3 and 4 hold (read from their states on 14 Dec 2026). */
const DEFAULT_MAX_AGE_S = 120;

/** `maxAgeS` is `max_age_s` of the index's state, where the service reports it. */
export function LiveLevel({ id, initial, accounts, maxAgeS = DEFAULT_MAX_AGE_S }: { id: number; initial: LevelView | null; accounts?: Accounts; maxAgeS?: number }) {
  const [view, setView] = useState(initial);
  // The level page this browser last read, which is the one to link.
  const [read, setRead] = useState<string | null>(null);
  const [now, setNow] = useState<number | null>(null);
  useEffect(() => {
    const url = ROLLUP;
    const program = PROGRAM;
    if (DEMO) return;
    const rpc = url && program ? createSolanaRpc(url) : null;
    // A stalled request must not stop the age indicator or hold a stale level on screen.
    const refreshAge = () => setNow(Date.now() / 1000);
    refreshAge();
    const clock = setInterval(refreshAge, 1_000);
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
        setRead(levels);
        const answer = readLevel(decodeLevelBoard(page.data), id, Date.now() / 1000, 86_400, 10_000);
        const slot = answer.level;
        if (!slot || "refused" in answer && answer.refused === "Stale") {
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

  const current = view && !(now && now - view.publishTime >= 86_400) ? view : null;
  const stale = current && now && now - current.publishTime > maxAgeS;
  // The announced line moves in five-second steps; the line under it counts every second and is not announced.
  const coarse = now && Math.floor(now / 5) * 5;
  const levelPage = read ?? accounts?.levelPage;
  // `null` from the service is an account that does not exist yet; an absent field is a service that does not say.
  const links = [
    accounts?.spec && <a href={onDevnet(accounts.spec)}>IndexSpec on Solana devnet</a>,
    levelPage ? <a href={onRollup(levelPage)}>Level page in the rollup</a> : accounts?.levelPage === null && "Level page not created yet",
    accounts?.state ? <a href={onRollup(accounts.state)}>Index state in the rollup</a> : accounts?.state === null && "Index state not created yet",
  ].filter(Boolean);
  return (
    <>
      {!current ? <p className="muted">Waiting for a current level.</p> : (
        <div className="level" aria-live="polite">
          <strong>{printLevel(current.level)}</strong>
          <span className="muted"> cap-weighted {printLevel(current.capLevel)}</span>
          <span className="chip">{DEMO ? "gap" : "On-chain gap vs cap"} {signedPct(current.level / current.capLevel - 1)}</span>
          <span className="chip" title={DEMO
            ? "Illustrative confidence for the sample data."
            : "Confidence weighted by sellable value. Stale prices widen the range."}>
            {DEMO ? "Sample confidence" : "Confidence"} ±{(current.confBps / 100).toFixed(2)}%
          </span>
          {current.state !== "live" && <span className="badge warn">{current.state}</span>}
          {stale && <span className="badge warn">stale</span>}
          <span className="muted">
            {" "}
            {DEMO ? "Sample closing level" : coarse && `${current.live} of ${current.n} fresh at update, oldest ${ago(current.publishTime, coarse)} ago`}
          </span>
        </div>
      )}
      {!DEMO && (
        <p className="muted provenance">
          {current && <>seq {current.seq.toLocaleString("en-US")}{now && <> · updated {ago(current.updatedAt, now)} ago</>}</>}
          {links.map((link, i) => <span key={i}>{(i > 0 || current) && " · "}{link}</span>)}
          <br />
          Computed on chain in a MagicBlock rollup from prices posted every minute. Starts at 1,000 when the index is activated.
          {" "}{DIRECT ? "Your browser reads the level page from the rollup every 2 s." : "The Depthmark service reads the level page from the rollup."}
        </p>
      )}
    </>
  );
}
