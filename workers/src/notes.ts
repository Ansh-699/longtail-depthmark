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
 *
 * Off: the Worker has no cron, no KV namespace and no `/api/note` route,
 * so nothing here runs. Turning it on means binding `NOTES` and `AI` and
 * calling `writeNotes` from a `scheduled` handler.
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

// The few binding methods used, so the Worker needs no types package.
interface Kv {
  put(key: string, value: string, options?: { expirationTtl?: number }): Promise<void>;
  delete(key: string): Promise<void>;
}
interface Ai {
  run(model: string, input: unknown): Promise<{ response?: unknown }>;
}

export interface NotesEnv {
  NOTES: Kv;
  AI: Ai;
  DEPTHMARK_API_URL: string;
  /** Secret, shared with the service. */
  SERVICE_TOKEN: string;
  ANTHROPIC_API_KEY?: string;
  ANTHROPIC_MODEL?: string;
}

const ATTRIBUTION = "Data by CoinGecko API. On-chain data provided by GeckoTerminal.";
const MODEL = "@cf/meta/llama-3.3-70b-instruct-fp8-fast";

/** Workers AI behind the note writer's one-function interface. */
export const workersAi =
  (ai: Ai): NoteModel =>
  async ({ system, user }) => {
    const answer = await ai.run(MODEL, {
      messages: [
        { role: "system", content: system },
        { role: "user", content: user },
      ],
      response_format: { type: "json_schema", json_schema: NOTE_SCHEMA },
      temperature: 0.2,
    });
    return typeof answer.response === "string" ? answer.response : JSON.stringify(answer.response ?? "");
  };

/** Length limits are enforced by parseNote after Claude's structured response. */
export const claude = (key: string, model = "claude-opus-5-5"): NoteModel =>
  async ({ system, user }) => {
    const result = await fetch("https://api.anthropic.com/v1/messages", {
      method: "POST",
      headers: { "anthropic-version": "2023-06-01", "x-api-key": key, "content-type": "application/json" },
      body: JSON.stringify({
        model, system, max_tokens: 750, messages: [{ role: "user", content: user }],
        output_config: { format: { type: "json_schema", schema: {
          ...NOTE_SCHEMA,
          properties: { headline: { type: "string" }, body: { type: "string" }, figures: { type: "array", items: { type: "string" } } },
        } } },
      }),
    });
    if (!result.ok) throw new Error(`Claude returned HTTP ${result.status}`);
    const answer = await result.json() as { content: { type: string; text?: string }[] };
    return answer.content.find((part) => part.type === "text")?.text ?? "";
  };

export async function writeNotes(env: NotesEnv): Promise<{ written: number; rejected: number }> {
  const base = env.DEPTHMARK_API_URL.replace(/\/$/, "");
  const headers = { authorization: `Bearer ${env.SERVICE_TOKEN}` };
  const list = await fetch(`${base}/v1/indices`, { headers });
  if (!list.ok) throw new Error(`Index service returned HTTP ${list.status}`);
  const { indices } = (await list.json()) as { indices: { id: number; status: string }[] };
  const model = env.ANTHROPIC_API_KEY ? claude(env.ANTHROPIC_API_KEY, env.ANTHROPIC_MODEL) : workersAi(env.AI);
  let [written, rejected] = [0, 0];
  for (const { id, status } of indices) {
    if (status !== "active") continue;
    const response = await fetch(`${base}/v1/index/${id}/week`, { headers }).catch(() => null);
    const facts = response?.ok ? await response.json().catch(() => null) as { id: number; asOf?: number; status: string } | null : null;
    const now = () => Math.floor(Date.now() / 1000);
    const expiry = (facts?.asOf ?? 0) + NOTE_TTL_SECONDS - 60;
    if (!facts || facts.id !== id || facts.status !== "active" || !Number.isSafeInteger(facts.asOf) || facts.asOf! > now() || expiry < now() + 60) {
      await env.NOTES.delete(noteKey(id));
      rejected++;
      continue;
    }
    const result = await writeNote(facts, model);
    const remaining = expiry - now();
    if ("note" in result && remaining >= 60) {
      await env.NOTES.put(noteKey(id), JSON.stringify({ ...result.note, attribution: ATTRIBUTION }), { expirationTtl: remaining });
      written++;
    } else {
      // No note is better than a wrong one: yesterday's is removed too.
      await env.NOTES.delete(noteKey(id));
      console.warn(`Note for index ${id} rejected`);
      rejected++;
    }
  }
  return { written, rejected };
}
