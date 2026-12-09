/**
 * The number guard: a note may only contain numbers that are in the facts
 * it was written from. A language model that invents a figure, rounds one
 * differently or does its own arithmetic is rejected, whatever else it
 * wrote.
 *
 * A number matches when its value equals a value in the facts. The note
 * may dress it: `$1,042.50`, `25%`, `-3.2%` (the sign can be in words:
 * "fell 3.2%"), `874M` for 874,000,000. It may not change it: `1,043` for
 * 1042.5 is a different number.
 */

const NUMBER = /(?<![A-Za-z0-9.])[-+−]?\$?\d[\d,]*(?:\.\d+)?\s?(?:[kKmMbB](?![A-Za-z])|%)?/g;
const SCALE: Record<string, number> = { k: 1e3, K: 1e3, m: 1e6, M: 1e6, b: 1e9, B: 1e9 };

/** Every number written in `text`, as `[what was written, its value]`. */
export function numbersIn(text: string): [string, number][] {
  const out: [string, number][] = [];
  for (const match of text.matchAll(NUMBER)) {
    const written = match[0].trim();
    const digits = written.replace(/[-+−$,%\s]/g, "");
    const suffix = digits.at(-1) ?? "";
    const scale = SCALE[suffix] ?? 1;
    const value = Number(scale === 1 ? digits : digits.slice(0, -1)) * scale;
    if (Number.isFinite(value)) out.push([written, value]);
  }
  return out;
}

/** Every number in a facts document: numeric values, and numbers inside its strings. */
export function factNumbers(facts: unknown, out: number[] = []): number[] {
  if (typeof facts === "number" && Number.isFinite(facts)) out.push(Math.abs(facts));
  else if (typeof facts === "string") for (const [, value] of numbersIn(facts)) out.push(value);
  else if (Array.isArray(facts)) for (const item of facts) factNumbers(item, out);
  else if (facts && typeof facts === "object") for (const value of Object.values(facts)) factNumbers(value, out);
  return out;
}

const same = (a: number, b: number) => Math.abs(a - b) <= 1e-9 * Math.max(1, Math.abs(a), Math.abs(b));

/** The numbers in `text` that are not in `facts`, as written. Empty means the text passes. */
export function unsupportedNumbers(text: string, facts: unknown): string[] {
  const known = factNumbers(facts);
  return numbersIn(text)
    .filter(([, value]) => !known.some((fact) => same(fact, value)))
    .map(([written]) => written);
}
