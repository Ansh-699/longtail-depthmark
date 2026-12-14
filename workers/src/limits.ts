/**
 * The D1 database behind the two things the Worker rations: sponsored
 * publishes (`relays`, see `sponsor.ts`) and previews (`preview_hits`,
 * here). No market data is stored in it.
 */

// The few binding methods used, so the Worker needs no types package.
export interface D1 {
  prepare(sql: string): {
    bind(...values: unknown[]): { first<T>(): Promise<T | null>; all<T>(): Promise<{ results: T[] }>; run(): Promise<unknown> };
  };
}

/** A whole number of at least `least` from a Worker variable, or `fallback` when it is unset or not one. */
export function setting(value: string | undefined, fallback: number, least = 0): number {
  const number = Number(value);
  return value !== undefined && value.trim() !== "" && Number.isSafeInteger(number) && number >= least ? number : fallback;
}

/**
 * Who a request is counted against: an IPv4 address, or the /64 of an IPv6
 * address. One home or phone holds a whole /64 and picks addresses in it
 * at will, so counting single IPv6 addresses would count nothing.
 */
export function clientKey(ip: string | null): string {
  const text = (ip ?? "").trim().toLowerCase().replace(/%.*$/, "");
  if (!text) return "unknown";
  if (!text.includes(":")) return text;
  // An IPv4 address written as IPv6.
  const mapped = /^(?:::|0:0:0:0:0:)ffff:(\d{1,3}(?:\.\d{1,3}){3})$/.exec(text);
  if (mapped) return mapped[1];
  const [head, tail, more] = text.split("::");
  // A dotted quad at the end stands for the last two groups.
  const groups = (part: string | undefined) => (part ? part.split(":").flatMap((group) => (group.includes(".") ? ["0", "0"] : [group])) : []);
  const [left, right] = [groups(head), groups(tail)];
  const all = tail === undefined ? left : [...left, ...Array<string>(Math.max(0, 8 - left.length - right.length)).fill("0"), ...right];
  if (more !== undefined || all.length !== 8 || all.some((group) => !/^[0-9a-f]{1,4}$/.test(group))) return text;
  return all.slice(0, 4).map((group) => parseInt(group, 16).toString(16)).join(":") + "::/64";
}

/**
 * Counts one preview for `client` in the current UTC hour and returns how
 * many it has now made. The count and the increment are one statement, so
 * simultaneous requests cannot share an allowance. Addresses are not kept
 * as written, and an hour's rows are dropped once it is over.
 */
export async function countPreview(db: D1, client: string, nowS: number): Promise<number> {
  const hour = Math.floor(nowS / 3_600);
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`${client}|${hour}`));
  const key = Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
  await db.prepare("DELETE FROM preview_hits WHERE hour < ?").bind(hour).run();
  const row = await db.prepare("INSERT INTO preview_hits (key, n, hour) VALUES (?, 1, ?) ON CONFLICT(key) DO UPDATE SET n = n + 1 RETURNING n").bind(key, hour).first<{ n: number }>();
  if (!row) throw new Error("The preview count was not recorded.");
  return row.n;
}
