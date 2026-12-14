/** CoinGecko's categories, as the service lists them at `/api/categories`: what a rule's sector may be. */

export interface Category {
  id: string;
  name: string;
}

/** The list out of the route's answer; `null` for anything else. */
export function parseCategories(body: unknown): Category[] | null {
  const list = Array.isArray(body) ? body : (body as { categories?: unknown } | null)?.categories;
  if (!Array.isArray(list)) return null;
  const out = list.filter((c): c is Category => typeof c?.id === "string" && typeof c?.name === "string" && c.id !== "");
  return out.length ? out : null;
}

const fold = (text: string) => text.trim().toLowerCase();

/** The category typed in full, by id or by name. */
export function findCategory(list: Category[], text: string): Category | null {
  const term = fold(text);
  return term ? list.find((c) => c.id === term || fold(c.name) === term) ?? null : null;
}

/** Categories whose name or id contains what was typed, those that start with it first. */
export function matchCategories(list: Category[], text: string, chosen: readonly string[], limit = 8): Category[] {
  const term = fold(text);
  if (!term) return [];
  const rank = (c: Category) => (c.id.startsWith(term) || fold(c.name).startsWith(term) ? 0 : 1);
  return list.filter((c) => !chosen.includes(c.id) && (c.id.includes(term) || fold(c.name).includes(term)))
    .sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name)).slice(0, limit);
}

/** The chosen ids that are not categories. */
export const unknownCategories = (list: Category[], chosen: readonly string[]) => {
  const ids = new Set(list.map((c) => c.id));
  return chosen.map((id) => id.trim()).filter((id) => id && !ids.has(id));
};
