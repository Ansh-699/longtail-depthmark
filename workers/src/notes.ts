/**
 * The weekly note: a few sentences about what an index did, written by a
 * language model from the week's facts and checked before anyone sees it.
 *
 * The model is behind `NoteModel`, one function from a prompt to text, so
 * the provider can change without touching the checks. It never sees
 * anything but the facts and never decides a number: the guard rejects any
 * note with a number that is not in the facts.
 *
 * Notes are kept for 24 hours and written again each day from fresh
 * facts. They are full of figures derived from CoinGecko data, which may
 * not be stored for longer.
 */
import { unsupportedNumbers } from "./guard.js";

export interface Note {
  headline: string;
  body: string;
  /** Short captions, each around one figure from the facts. */
  figures: string[];
}

/** Text in, text out. The text is expected to be the note as JSON. */
export type NoteModel = (prompt: { system: string; user: string }) => Promise<string>;

export const NOTE_TTL_SECONDS = 24 * 3_600;
export const MAX_HEADLINE = 90;
export const MAX_BODY = 900;
export const MAX_FIGURES = 4;

export const NOTE_SCHEMA = {
  type: "object",
  properties: {
    headline: { type: "string", maxLength: MAX_HEADLINE },
    body: { type: "string", maxLength: MAX_BODY },
    figures: { type: "array", items: { type: "string" }, maxItems: MAX_FIGURES },
  },
  required: ["headline", "body", "figures"],
  additionalProperties: false,
} as const;

export const SYSTEM = [
  "You write a short weekly note about one crypto sector index for readers who hold the tokens in it.",
  "The index weights tokens by sellable value: the dollars that could be sold into on-chain liquidity at the stated price impact. Its twin weights the same tokens by market cap.",
  "Use only the facts in the JSON you are given. Every number you write must appear in that JSON exactly as it is there; do not round, convert, add, subtract or compare numbers yourself. If a fact is null, do not mention it.",
  "Plain sentences, no advice, no predictions, no adjectives about performance that the numbers do not show.",
  `Answer with JSON only: {"headline": string up to ${MAX_HEADLINE} characters, "body": string up to ${MAX_BODY} characters, "figures": up to ${MAX_FIGURES} short captions}.`,
].join("\n");

export const prompt = (facts: unknown) => ({ system: SYSTEM, user: JSON.stringify(facts) });

/** The model's answer as a note, or why it is not one. Accepts the JSON bare or inside a code fence. */
export function parseNote(raw: string): { note: Note } | { error: string } {
  const text = raw.trim().replace(/^```(?:json)?\s*/i, "").replace(/\s*```$/, "");
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return { error: "not JSON" };
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) return { error: "not an object" };
  const { headline, body, figures, ...rest } = value as Record<string, unknown>;
  if (Object.keys(rest).length > 0) return { error: `unexpected keys: ${Object.keys(rest).join(", ")}` };
  if (typeof headline !== "string" || headline.trim() === "" || headline.length > MAX_HEADLINE) return { error: "headline missing or too long" };
  if (typeof body !== "string" || body.trim() === "" || body.length > MAX_BODY) return { error: "body missing or too long" };
  if (!Array.isArray(figures) || figures.length > MAX_FIGURES || figures.some((f) => typeof f !== "string")) return { error: "figures must be up to four strings" };
  return { note: { headline: headline.trim(), body: body.trim(), figures: (figures as string[]).map((f) => f.trim()) } };
}

export type NoteResult = { note: Note } | { rejected: string; unsupported?: string[] };

/** Parses and checks a model's answer against the facts it was given. */
export function checkNote(raw: string, facts: unknown): NoteResult {
  const parsed = parseNote(raw);
  if ("error" in parsed) return { rejected: parsed.error };
  const { note } = parsed;
  const unsupported = unsupportedNumbers([note.headline, note.body, ...note.figures].join("\n"), facts);
  if (unsupported.length > 0) return { rejected: "numbers that are not in the facts", unsupported };
  return { note };
}

/** One note: ask the model, check the answer, and ask once more if it failed. No note is better than a wrong one. */
export async function writeNote(facts: unknown, model: NoteModel, attempts = 2): Promise<NoteResult> {
  let last: NoteResult = { rejected: "the model was not asked" };
  for (let attempt = 0; attempt < attempts; attempt++) {
    try {
      last = checkNote(await model(prompt(facts)), facts);
    } catch (error) {
      last = { rejected: `the model failed: ${error instanceof Error ? error.message : String(error)}` };
    }
    if ("note" in last) return last;
  }
  return last;
}

export const noteKey = (indexId: number) => `note:${indexId}`;
