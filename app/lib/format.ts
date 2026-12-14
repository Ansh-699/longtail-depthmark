/** How numbers are printed, in one place. */

/** `$874M`, `$91.0k`, `$62`. */
export function usd(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "–";
  const abs = Math.abs(value);
  const [scaled, suffix] = abs >= 1e9 ? [value / 1e9, "B"] : abs >= 1e6 ? [value / 1e6, "M"] : abs >= 1e3 ? [value / 1e3, "k"] : [value, ""];
  const digits = suffix === "" || Math.abs(scaled) >= 100 ? 0 : Math.abs(scaled) >= 10 ? 1 : 2;
  return `$${scaled.toFixed(digits)}${suffix}`;
}

/** A fraction as a percentage: `0.0322` is `3.22%`, `0.000104` is `0.010%`. */
export function pct(fraction: number | null | undefined, digits = 2): string {
  if (fraction === null || fraction === undefined || !Number.isFinite(fraction)) return "–";
  const value = fraction * 100;
  // Under 1%, two significant digits: a sellable share of 0.0104% is not "0.01%".
  if (value !== 0 && Math.abs(value) < 1) return `${value.toPrecision(2)}%`;
  return `${value.toFixed(digits)}%`;
}

/** `+3.22%`, `−1.84%`. */
export const signedPct = (fraction: number | null | undefined, digits = 2) => (fraction === null || fraction === undefined || !Number.isFinite(fraction) ? "–" : `${fraction > 0 ? "+" : fraction < 0 ? "−" : ""}${pct(Math.abs(fraction), digits)}`);

/** An index level: `1,042.50`. */
export const level = (value: number | null | undefined) => (value === null || value === undefined || !Number.isFinite(value) ? "–" : value.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 }));

/** Basis points as a percentage: `2500` is `25%`. */
export const bps = (value: number) => `${(value / 100).toFixed(value % 100 === 0 ? 0 : 2)}%`;

/** `4vJ9…LKi`. */
export const short = (address: string) => (address.length <= 10 ? address : `${address.slice(0, 4)}…${address.slice(-4)}`);

/** How long ago, for a "last updated" line: `12 s`, `4 min`, `3 h`. */
export function ago(unixSeconds: number, now = Date.now() / 1000): string {
  const elapsed = Math.max(0, Math.round(now - unixSeconds));
  if (elapsed < 90) return `${elapsed} s`;
  if (elapsed < 5_400) return `${Math.round(elapsed / 60)} min`;
  return `${Math.round(elapsed / 3_600)} h`;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** `14 Dec 2026`, in UTC. */
export function utcDate(unixSeconds: number): string {
  const date = new Date(unixSeconds * 1000);
  return `${date.getUTCDate()} ${MONTHS[date.getUTCMonth()]} ${date.getUTCFullYear()}`;
}

/** `08:14:02 UTC`, with the date in front once it is not today's. */
export function utcTime(unixSeconds: number, now = Date.now() / 1000): string {
  const time = `${new Date(unixSeconds * 1000).toISOString().slice(11, 19)} UTC`;
  return Math.floor(unixSeconds / 86_400) === Math.floor(now / 86_400) ? time : `${utcDate(unixSeconds)} ${time}`;
}

/**
 * `next measurement planned 22:06:15 UTC`, from the time the service says
 * its next depth pass starts (`nextDepthAt`). Empty when the service names
 * no time or the time has passed: the page never works one out for itself.
 */
export function nextMeasurement(at: number | null | undefined, now: number): string {
  return typeof at === "number" && Number.isFinite(at) && at > now ? `next measurement planned ${utcTime(at, now)}` : "";
}

const EXPLORER = "https://explorer.solana.com/address/";
const ROLLUP_RPC = process.env.NEXT_PUBLIC_ER_RPC_URL || "https://devnet-as.magicblock.app";

/** Explorer pages: an account on Solana devnet, an account in the rollup, a mint on mainnet. */
export const onDevnet = (account: string) => `${EXPLORER}${account}?cluster=devnet`;
export const onRollup = (account: string, rpc = ROLLUP_RPC) => `${EXPLORER}${account}?cluster=custom&customUrl=${encodeURIComponent(rpc)}`;
export const onMainnet = (mint: string) => `${EXPLORER}${mint}`;
