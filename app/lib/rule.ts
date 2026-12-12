/**
 * The rule a creator composes, in the browser. `canonical` writes the same
 * bytes as `indexmath::rules::Rule::canonical` (keys in struct order, lists
 * sorted and deduplicated, empty parts left out), so the text a creator
 * signs is the text the service parses. `lib/rule.test.ts` holds both to
 * the strings in the Rust tests.
 */

export type By = "sellable" | "market_cap";

export interface RuleForm {
  categories: string[];
  include: string[];
  exclude: string[];
  /** Hours; unset leaves the new-launch screener out. */
  megafilterAgeHMax?: number;
  sellableMin: number;
  fdvMin?: number;
  poolAgeHMin: number;
  noHoneypot: boolean;
  selectBy: By;
  top: number;
  weightBy: By;
  capBps: number;
  impactBps: number;
}

export const DEFAULT_RULE: RuleForm = {
  categories: [],
  include: [],
  exclude: [],
  sellableMin: 5_000,
  poolAgeHMin: 72,
  noHoneypot: false,
  selectBy: "sellable",
  top: 20,
  weightBy: "sellable",
  capBps: 2_500,
  impactBps: 200,
};

export const MAX_RULE_BYTES = 510;
const tidy = (list: string[]) => [...new Set(list.map((item) => item.trim()).filter(Boolean))].sort();

export function canonical(form: RuleForm): string {
  const [categories, include, exclude] = [tidy(form.categories), tidy(form.include), tidy(form.exclude)];
  const rule = {
    v: 1,
    universe: {
      ...(categories.length ? { categories } : {}),
      ...(form.megafilterAgeHMax !== undefined ? { megafilter: { age_h_max: form.megafilterAgeHMax } } : {}),
      ...(include.length ? { include } : {}),
      ...(exclude.length ? { exclude } : {}),
    },
    filter: {
      sellable_min: form.sellableMin,
      ...(form.fdvMin !== undefined ? { fdv_min: form.fdvMin } : {}),
      pool_age_h_min: form.poolAgeHMin,
      ...(form.noHoneypot ? { checks: ["no_honeypot"] } : {}),
    },
    select: { by: form.selectBy, top: form.top },
    weight: { by: form.weightBy, cap_bps: form.capBps },
    impact_bps: form.impactBps,
  };
  return JSON.stringify(rule);
}

/** The fewest constituents the index can hold: 5, or as many as the cap needs to reach 100%. */
export const minConstituents = (capBps: number) => Math.max(5, Math.ceil(10_000 / Math.max(1, capBps)));

/** What `CreateIndex` takes besides the name and the rule. */
export const params = (form: RuleForm) => ({ minN: minConstituents(form.capBps), topN: form.top, capBps: form.capBps, impactBps: form.impactBps });

const SLUG = /^[a-z0-9-]{1,64}$/;
const MINT = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
const whole = (n: number | undefined) => n === undefined || (Number.isSafeInteger(n) && n >= 0);

/** Why the service would refuse the rule; empty when it would not. The same bounds as `Rule::checked`. */
export function problems(form: RuleForm): string[] {
  const out: string[] = [];
  const [categories, include, exclude] = [tidy(form.categories), tidy(form.include), tidy(form.exclude)];
  if (!categories.length && !include.length && form.megafilterAgeHMax === undefined) out.push("Choose at least one category or token.");
  const badCategory = categories.find((c) => !SLUG.test(c));
  if (badCategory) out.push(`"${badCategory}" is not a category id.`);
  const badMint = [...include, ...exclude].find((m) => !MINT.test(m));
  if (badMint) out.push(`"${badMint}" is not a token address.`);
  const both = include.find((m) => exclude.includes(m));
  if (both) out.push(`${both} is both included and excluded.`);
  if (!Number.isInteger(form.top) || form.top < 5 || form.top > 25) out.push("An index holds 5 to 25 tokens.");
  else if (!Number.isInteger(form.capBps) || form.capBps > 10_000 || form.capBps * form.top < 10_000) out.push(`With ${form.top} tokens the cap must be between ${Math.ceil(10_000 / form.top) / 100}% and 100%.`);
  if (!Number.isInteger(form.impactBps) || form.impactBps < 50 || form.impactBps > 500) out.push("Price impact is between 0.5% and 5%.");
  if (!Number.isSafeInteger(form.sellableMin) || form.sellableMin < 5_000) out.push("The sellable floor is at least $5,000.");
  if (!Number.isInteger(form.poolAgeHMin) || form.poolAgeHMin < 72 || form.poolAgeHMin > 4294967295) out.push("Set the minimum pool age between 72 and 4,294,967,295 hours.");
  if (!whole(form.fdvMin) || !whole(form.megafilterAgeHMax)) out.push("Use whole numbers.");
  const length = new TextEncoder().encode(canonical(form)).length;
  if (length > MAX_RULE_BYTES) out.push(`The rule is ${length} bytes; ${MAX_RULE_BYTES} fit on chain. Remove some tokens.`);
  return out;
}

/** Only restore controls for a canonical rule this editor can express.
 * Round-tripping avoids silently dropping a publisher's extra conditions. */
export function editableRule(text: string): RuleForm | null {
  if (!text || text.length > MAX_RULE_BYTES) return null;
  try {
    const r = JSON.parse(text);
    if (r.weight.by !== "sellable" || !["sellable", "market_cap"].includes(r.select.by)) return null;
    const form: RuleForm = {
      ...DEFAULT_RULE,
      categories: r.universe.categories ?? [],
      include: r.universe.include ?? [],
      exclude: r.universe.exclude ?? [],
      sellableMin: r.filter.sellable_min,
      fdvMin: r.filter.fdv_min,
      poolAgeHMin: r.filter.pool_age_h_min,
      selectBy: r.select.by,
      top: r.select.top,
      capBps: r.weight.cap_bps,
      impactBps: r.impact_bps,
    };
    if (![form.categories, form.include, form.exclude].every(Array.isArray)) return null;
    return !problems(form).length && canonical(form) === text ? form : null;
  } catch {
    return null;
  }
}
