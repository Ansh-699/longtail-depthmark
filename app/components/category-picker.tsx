"use client";
import { useEffect, useState } from "react";

import { findCategory, matchCategories, parseCategories, type Category } from "../lib/categories";

export interface Catalog {
  /** `null` until the list has loaded. */
  list: Category[] | null;
  failed: boolean;
  retry(): void;
}

/** CoinGecko's category list from the service, once per page. */
export function useCategories(enabled: boolean): Catalog {
  const [state, setState] = useState<{ list: Category[] | null; failed: boolean }>({ list: null, failed: false });
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (!enabled) return;
    const controller = new AbortController();
    setState({ list: null, failed: false });
    fetch("/api/categories", { signal: controller.signal })
      .then(async (response) => {
        const list = response.ok ? parseCategories(await response.json()) : null;
        if (!list) throw new Error("no list");
        setState({ list, failed: false });
      })
      .catch(() => { if (!controller.signal.aborted) setState({ list: null, failed: true }); });
    return () => controller.abort();
  }, [enabled, attempt]);
  return { ...state, retry: () => setAttempt((n) => n + 1) };
}

/** The rule's sector: one or more CoinGecko categories, found by typing. Only a listed category can be added. */
export function CategoryPicker({ catalog, chosen, onChange }: { catalog: Catalog; chosen: string[]; onChange(next: string[]): void }) {
  const [query, setQuery] = useState("");
  const [error, setError] = useState("");
  const { list } = catalog;
  const matches = list ? matchCategories(list, query, chosen) : [];
  const nameOf = (id: string) => list?.find((c) => c.id === id)?.name;
  const add = (category: Category) => {
    if (!chosen.includes(category.id)) onChange([...chosen, category.id]);
    setQuery("");
    setError("");
  };
  // Typed text counts only when it names a category, or narrows the list to one.
  const submit = () => {
    if (!list || !query.trim()) return;
    const found = findCategory(list, query) ?? (matches.length === 1 ? matches[0] : null);
    if (found) add(found);
    else setError(`“${query.trim()}” is not a CoinGecko category. Pick one from the list.`);
  };
  return (
    <fieldset className="sector-picker">
      <legend>Sector</legend>
      {chosen.length > 0 && <ul className="chosen" aria-label="Chosen categories">
        {chosen.map((id) => (
          <li key={id}>
            <span>{nameOf(id) ?? id} {nameOf(id) && <code>{id}</code>}</span>
            <button type="button" className="text-button" aria-label={`Remove ${nameOf(id) ?? id}`} onClick={() => onChange(chosen.filter((c) => c !== id))}>Remove</button>
          </li>
        ))}
      </ul>}
      <label htmlFor="category">
        Add a CoinGecko category
        <input id="category" role="combobox" aria-expanded={matches.length > 0} aria-controls="category-matches" aria-autocomplete="list"
          autoComplete="off" spellCheck={false} disabled={!list} value={query}
          placeholder={list ? `Search ${list.length} categories` : "Search categories"}
          onChange={(event) => { setQuery(event.target.value); setError(""); }}
          onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); submit(); } }} />
      </label>
      <ul className="matches" id="category-matches" aria-label="Matching categories">
        {matches.map((category) => (
          <li key={category.id}>
            <button type="button" className="text-button" onClick={() => add(category)}>{category.name} <code>{category.id}</code></button>
          </li>
        ))}
      </ul>
      {list && query.trim() && !matches.length && !error && <p className="muted" role="status">
        {findCategory(list, query) ? "Already chosen." : "No category matches."}
      </p>}
      {error && <p className="error" role="alert">{error}</p>}
      {!list && !catalog.failed && <p className="muted" role="status">Loading CoinGecko categories…</p>}
      {catalog.failed && <p className="error" role="alert">
        The category list did not load, so no category can be added. <button type="button" className="text-button" onClick={catalog.retry}>Retry</button>
      </p>}
      <p className="muted">Membership is CoinGecko’s list for each category at the time of the measurement.</p>
    </fieldset>
  );
}
