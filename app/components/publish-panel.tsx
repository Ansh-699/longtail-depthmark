"use client";
/** What /create shows between an active preview and Publish: who pays, and which wallet signs. */
import { useEffect, useState } from "react";

import { onDevnet, short, utcTime } from "../lib/format";
import type { Session } from "../lib/session";

/**
 * `GET /api/relay`: the sponsor wallet, what is left of today's allowance,
 * and the places the service has for visitors' indices. Any field may be
 * absent.
 */
export interface Sponsor {
  relayer?: string;
  lamports?: number;
  remainingToday?: number;
  perWallet?: number;
  perPublishLamports?: number;
  /** How many visitors' indices the service serves at once, and how many of those places are free now. */
  visitorPlaces?: number;
  visitorPlacesFree?: number;
  /** Seconds a visitor's index is served. */
  visitorTtlS?: number | null;
  /** Unix seconds at which the next place comes back. */
  visitorPlaceFreeAt?: number | null;
}

const RELAYER = process.env.NEXT_PUBLIC_RELAYER;
const sol = (lamports: number) => `${(lamports / 1e9).toLocaleString("en-US", { maximumFractionDigits: 4 })} SOL`;
const count = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);
const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
/** `48 hours`, `90 minutes`. */
const span = (seconds: number) => seconds % 3_600 === 0 ? plural(seconds / 3_600, "hour", "hours") : plural(Math.round(seconds / 60), "minute", "minutes");

/**
 * Whether the service has a place for one more visitor's index, as a
 * sentence, read before any wallet is asked to sign. `full` is true when
 * it has none: the service would refuse the publish. Null when the relay
 * did not report the places.
 */
export function placesLine(sponsor: Sponsor | null, now = Date.now() / 1000): { full: boolean; text: string } | null {
  if (!sponsor || !count(sponsor.visitorPlacesFree) || !count(sponsor.visitorPlaces)) return null;
  const { visitorPlaces: places, visitorPlacesFree: free, visitorTtlS: ttl, visitorPlaceFreeAt: freeAt } = sponsor;
  if (free <= 0) {
    const until = count(freeAt) && freeAt > now ? ` until ${utcTime(freeAt, now)}` : " right now";
    const all = places === 1 ? "The one visitor place is" : places === 2 ? "Both visitor places are" : `All ${places} visitor places are`;
    return { full: true, text: `${all} taken${until}. You can still preview a rule.` };
  }
  const served = count(ttl) && ttl > 0 ? ` A published index is served for ${span(ttl)}, then suspended.` : "";
  return { full: false, text: `${free} of ${plural(places, "visitor place", "visitor places")} ${free === 1 ? "is" : "are"} free.${served}` };
}

/** Why a publish would be refused right now, where the relay's status already says so. */
export function sponsorRefusal(sponsor: Sponsor | null, now = Date.now() / 1000): string | null {
  if (!sponsor) return null;
  if (sponsor.relayer && RELAYER && sponsor.relayer !== RELAYER) return "This site was built for a different sponsor wallet than the relay uses. Publishing is off until the two agree.";
  if (count(sponsor.remainingToday) && sponsor.remainingToday <= 0) return "No sponsored publishes are left today: the day’s allowance is used, or the sponsor wallet is too low.";
  if (count(sponsor.lamports) && count(sponsor.perPublishLamports) && sponsor.lamports < sponsor.perPublishLamports) return "The sponsor wallet is empty today.";
  // The service prices a fixed number of visitors' indices: with none free it would refuse after the wallet had signed.
  const places = placesLine(sponsor, now);
  if (places?.full) return places.text;
  return null;
}

/** The places for visitors' indices, shown when /create opens: a visitor learns whether publishing is open before previewing or connecting. */
export function PlacesLine({ sponsor }: { sponsor: Sponsor | null }) {
  const places = placesLine(sponsor);
  return places && <p className={places.full ? "error" : "muted"} role="status">{places.text}</p>;
}

/** The relay's status, read when `enabled` turns true and again whenever `revision` changes. */
export function useSponsor(enabled: boolean, revision: unknown) {
  const [state, setState] = useState<{ sponsor: Sponsor | null; failed: boolean }>({ sponsor: null, failed: false });
  useEffect(() => {
    if (!enabled) return;
    const controller = new AbortController();
    fetch("/api/relay", { signal: controller.signal, cache: "no-store" })
      .then(async (response) => {
        const body = response.ok ? await response.json() as Sponsor | null : null;
        if (!body || typeof body !== "object") throw new Error("no status");
        setState({ sponsor: body, failed: false });
      })
      .catch(() => { if (!controller.signal.aborted) setState({ sponsor: null, failed: true }); });
    return () => controller.abort();
  }, [enabled, revision]);
  return state;
}

export function SponsorLine({ sponsor, failed }: { sponsor: Sponsor | null; failed: boolean }) {
  if (failed) return <p className="muted" role="status">The relay did not report the sponsor’s status. Publishing may be refused.</p>;
  if (!sponsor) return <p className="muted" role="status">Checking the sponsor wallet…</p>;
  const refusal = sponsorRefusal(sponsor);
  return (
    <p className={refusal ? "error" : "muted"} role="status">
      {refusal ?? <>
        Sponsored on devnet{count(sponsor.remainingToday) && <>: {sponsor.remainingToday} left today</>}.
        {" "}The sponsor wallet{sponsor.relayer && <> <a href={onDevnet(sponsor.relayer)}>{short(sponsor.relayer)}</a></>}
        {count(sponsor.lamports) && <> holds {sol(sponsor.lamports)} and</>} pays the rent and fees
        {count(sponsor.perPublishLamports) && <> ({sol(sponsor.perPublishLamports)} an index)</>}
        {count(sponsor.perWallet) && <>, for up to {sponsor.perWallet} {sponsor.perWallet === 1 ? "index" : "indices"} per wallet</>}.
        {" "}Your wallet needs no SOL.
      </>}
    </p>
  );
}

const INSTALL = [
  ["Phantom", "https://phantom.com/download"],
  ["Solflare", "https://solflare.com/download"],
  ["Backpack", "https://backpack.app/download"],
] as const;

/** The wallets found in this browser, or where to get one. */
export function WalletChoice({ session }: { session: Session }) {
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  if (!session.ready) return <p className="muted" role="status">Looking for a connected wallet…</p>;
  const connect = async (name: string) => {
    setBusy(name);
    setError("");
    try {
      await session.connect(name);
    } catch (failure) {
      setError(`${name} did not connect: ${failure instanceof Error ? failure.message : String(failure)}`);
    } finally {
      setBusy("");
    }
  };
  return (
    <div className="wallets">
      <h3>Connect wallet</h3>
      {session.wallets.length ? (
        <ul>
          {session.wallets.map(({ name, icon }) => (
            <li key={name}>
              <button type="button" className="secondary" disabled={!!busy} onClick={() => connect(name)}>
                {/* An extension supplies its icon: show it only as an inline image. */}
                {icon.startsWith("data:image/") && <img src={icon} alt="" width="20" height="20" />}
                {busy === name ? `Waiting for ${name}…` : name}
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p>
          No Solana wallet was found in this browser. Install{" "}
          {INSTALL.map(([name, url], i) => <span key={name}>{i > 0 && (i === INSTALL.length - 1 ? " or " : ", ")}<a href={url} target="_blank" rel="noreferrer">{name}</a></span>)}
          , then reload this page.
        </p>
      )}
      <p className="muted">Set the wallet to Solana devnet first. The index is published there, and the wallet signs as its creator.</p>
      {session.privy.enabled && (
        session.privy.signedIn
          ? <p role="status">Setting up your Solana wallet…</p>
          : <button type="button" className="secondary" disabled={!session.privy.ready || !!busy} onClick={session.privy.login}>Continue with email</button>
      )}
      {error && <p className="error" role="alert">{error}</p>}
    </div>
  );
}
