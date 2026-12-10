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

/** A number as written: negative when a minus sign was written in front of it. */
const signed = (written: string, value: number) => (/^[-−]/.test(written) ? -value : value);

/** Every number in a facts document, with its sign: numeric values, and numbers inside its strings. */
function signedFacts(facts: unknown, out: number[] = []): number[] {
  if (typeof facts === "number" && Number.isFinite(facts)) out.push(facts);
  else if (typeof facts === "string") for (const [written, value] of numbersIn(facts)) out.push(signed(written, value));
  else if (Array.isArray(facts)) for (const item of facts) signedFacts(item, out);
  else if (facts && typeof facts === "object") for (const value of Object.values(facts)) signedFacts(value, out);
  return out;
}

/** Every number in a facts document: numeric values, and numbers inside its strings. */
export const factNumbers = (facts: unknown): number[] => signedFacts(facts).map(Math.abs);

const same = (a: number, b: number) => Math.abs(a - b) <= 1e-9 * Math.max(1, Math.abs(a), Math.abs(b));

/**
 * The numbers in `text` that are not in `facts`, as written. Empty means the
 * text passes. A number written with a sign must have that sign in the facts.
 */
export function unsupportedNumbers(text: string, facts: unknown): string[] {
  const known = signedFacts(facts);
  return numbersIn(text)
    .filter(([written, value]) => !known.some((fact) => (/^[-+−]/.test(written) ? same(fact, signed(written, value)) : same(Math.abs(fact), value))))
    .map(([written]) => written);
}
