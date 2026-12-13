"use client";
import { useEffect, useMemo, useState } from "react";

import { Attribution } from "../components/attribution";
import { CopyButton } from "../components/copy-button";
import { Weights } from "../components/weights";
import { compareWeights } from "../lib/analysis";
import { IndexChart } from "../components/index-chart";
import { DEMO, MARKET, type Preview } from "../lib/api";
import { bps, pct, short, usd } from "../lib/format";
import { Auth, useSession } from "../lib/privy";
import { publish, type Published } from "../lib/publish";
import { canonical, DEFAULT_RULE, editableRule, minConstituents, problems, type RuleForm } from "../lib/rule";

const CATEGORIES = ["artificial-intelligence", "ai-agents", "solana-meme-coins", "xstocks-ecosystem", "depin", "real-world-assets-rwa"];

const SECTORS = new Map(MARKET ? [
  ["solana-meme-coins", "Meme coins"],
  ["solana-defi", "Solana DeFi"],
  ["xstocks-ecosystem", "xStocks"],
] : [
  ["artificial-intelligence", "AI agents"],
  ["sample-cloud-compute", "Cloud compute"],
  ["sample-data-networks", "Data networks"],
]);

const initial: RuleForm = { ...DEFAULT_RULE, categories: [MARKET ? "solana-meme-coins" : CATEGORIES[0]] };

function Composer() {
  const session = useSession();
  const [form, setForm] = useState<RuleForm>(initial);
  const [baseline, setBaseline] = useState<Preview | null>(null);
  const [restoreError, setRestoreError] = useState("");
  useEffect(() => {
    const text = new URLSearchParams(location.hash.slice(1)).get("rule");
    if (text === null) return;
    const draft = editableRule(text);
    if (!draft || (DEMO && (!SECTORS.has(draft.categories.join()) || draft.include.length))) {
      setRestoreError("This rule uses settings unavailable here. Showing the default rule.");
      return;
    }
    setForm(draft);
  }, []);
  const [name, setName] = useState("");
  const [preview, setPreview] = useState<Preview | null>(null);
  const [previewError, setPreviewError] = useState("");
  const [requested, setRequested] = useState("");
  const [revision, refresh] = useState(0);
  const [live, setLive] = useState(false);
  const [state, setState] = useState<{ busy?: boolean; error?: string; done?: Published }>({});
  const refused = useMemo(() => problems(form), [form]);
  const rule = useMemo(() => canonical(form), [form]);
  const set = <K extends keyof RuleForm>(key: K, value: RuleForm[K]) => {
    setPreviewError("");
    setRequested("");
    if (!DEMO) setPreview(null);
    setForm((old) => ({ ...old, [key]: value }));
  };

  function reset() {
    setForm(initial);
    setName("");
    setState({});
    if (!DEMO) setPreview(null);
    setPreviewError("");
    setRestoreError("");
    setBaseline(null);
    setRequested("");
    history.replaceState(null, "", location.pathname);
  }

  useEffect(() => {
    if (!baseline || (DEMO && !MARKET)) return;
    const expiry = setTimeout(() => setBaseline(null), (baseline.snapshot.asOf + (MARKET ? 900 : 600)) * 1000 - Date.now());
    return () => clearTimeout(expiry);
  }, [baseline]);

  useEffect(() => {
    if ((DEMO && !MARKET) || !preview) return;
    const expiry = setTimeout(() => {
      setRequested("");
      setPreview(null);
      if (MARKET) refresh(n => n + 1);
      else if (!state.done) setPreviewError("The ten-minute preview expired. Preview the rule again to refresh the weights.");
    }, (preview.snapshot.asOf + (MARKET ? 900 : 600)) * 1000 - Date.now());
    return () => clearTimeout(expiry);
  }, [preview, state.done]);

  useEffect(() => {
    if (!MARKET) return;
    const update = () => { if (!document.hidden) refresh(n => n + 1); };
    const timer = setInterval(update, 180000);
    document.addEventListener("visibilitychange", update);
    return () => { clearInterval(timer); document.removeEventListener("visibilitychange", update); };
  }, []);

  // Hosted previews share the same bounded market feed as the index pages.
  const pinned = MARKET ? baseline?.canonicalRule : undefined;
  const measuring = !refused.length && (DEMO || (session.signedIn && requested === rule));
  useEffect(() => {
    if (!measuring || state.done) return;
    const controller = new AbortController();
    const timer = setTimeout(async () => {
      try {
        const token = DEMO ? null : await session.token();
        if (!DEMO && !token) throw new Error("Sign in to preview.");
        const response = await fetch("/api/preview", {
          method: "POST", signal: controller.signal,
          headers: { "content-type": "application/json", ...(token ? { authorization: `Bearer ${token}` } : {}) },
          body: JSON.stringify({ rule, pinned }),
        });
        const result = await response.json();
        if (!response.ok) throw new Error(result.error || "Preview failed. Please retry.");
        if (result.canonicalRule !== rule) throw new Error("The preview returned a different rule.");
        if (MARKET && !((result.snapshot?.asOf + 900) * 1000 > Date.now())) throw new Error("Market snapshot expired.");
        if (pinned && (result.baseline?.canonicalRule !== pinned || result.baseline.snapshot.asOf !== result.snapshot.asOf)) throw new Error("Unable to match both rules to one measurement.");
        if (!controller.signal.aborted) {
          if (pinned) setBaseline(result.baseline);
          setPreviewError("");
          setPreview(result);
        }
      } catch (error) {
        if (!controller.signal.aborted) {
          setPreviewError(error instanceof Error ? error.message : "Preview failed.");
          setRequested("");
          setPreview(null);
        }
      }
    }, 250);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [rule, measuring, state.done, revision, pinned]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const done = state.done;
    if (!done) return;
    const controller = new AbortController();
    const timer = setInterval(async () => {
      try {
        const response = await fetch(`/api/index/${done.id}`, { signal: controller.signal, cache: "no-store" });
        if (!response.ok) return;
        const { index } = await response.json();
        if (index?.spec === done.spec && index.status === "active" && index.level) {
          setLive(true);
          clearInterval(timer);
        }
      } catch { /* A confirmed index may take a few passes to appear. */ }
    }, 5_000);
    return () => { clearInterval(timer); controller.abort(); };
  }, [state.done]);

  async function onPublish() {
    if (state.busy || state.done || !preview || preview.canonicalRule !== rule || !preview.snapshot.selection.active) return;
    if (Date.now() >= (preview.snapshot.asOf + 600) * 1000) {
      setRequested("");
      setPreview(null);
      setPreviewError("The preview expired. Preview the rule again before signing.");
      return;
    }
    setState({ busy: true });
    try {
      const token = await session.token();
      if (!token) throw new Error("Sign in first.");
      setState({ done: await publish(form, name.trim(), session.wallet, token) });
    } catch (error) {
      setState({ error: error instanceof Error ? error.message : String(error) });
    }
  }

  const selection = !refused.length && preview?.canonicalRule === rule ? preview.snapshot.selection : null;
  const reference = baseline?.snapshot.selection;
  const pinnedSector = DEMO && baseline ? SECTORS.get(editableRule(baseline.canonicalRule)?.categories[0] ?? "") : null;
  const delta = reference && selection?.active ? compareWeights(reference.constituents, selection.constituents) : null;
  const nameTooLong = new TextEncoder().encode(name.trim()).length > 32;
  return (
    <div className="split composer">
      <form onSubmit={(event) => event.preventDefault()}>
        <fieldset disabled={state.busy || !!state.done} className="editor">
          <div className="headline">
            <h2>Selection rule</h2><button type="button" onClick={reset} className="text-button">Reset</button>
          </div>
          {restoreError && <p role="alert" className="error">{restoreError}</p>}
        {!DEMO && (
        <label>
          Name
          <input value={name} maxLength={32} onChange={(event) => setName(event.target.value)} placeholder="AI agents" />
          {nameTooLong && <span className="error">Choose a name within 32 UTF-8 bytes.</span>}
        </label>
        )}
        {DEMO ? <>
          <p className="sample">{MARKET ? "Compare current pool reserves and market caps across three Solana sectors." : "Invented prices and pools. Change sectors to compare the same rule across markets."}</p>
          <label>{MARKET ? "Sector" : "Sample sector"}
            <select value={form.categories[0]} onChange={event => set("categories", [event.target.value])}>
              {[...SECTORS].map(([key, name]) => <option key={key} value={key}>{name}</option>)}
            </select>
          </label>
        </> : (
        <fieldset>
          <legend>Sector</legend>
          {Array.from(new Set([...CATEGORIES, ...form.categories])).map((category) => (
            <label key={category} className="check">
              <input
                type="checkbox"
                checked={form.categories.includes(category)}
                onChange={(event) => set("categories", event.target.checked ? [...form.categories, category] : form.categories.filter((c) => c !== category))}
              />
              {category}
            </label>
          ))}
        </fieldset>
        )}
        <label htmlFor="top">
          Maximum tokens <output>{form.top}</output>
          <input id="top" type="range" min={5} max={25} value={form.top} onChange={(event) => set("top", Number(event.target.value))} />
        </label>
        <label htmlFor="capBps">
          Cap per token <output>{bps(form.capBps)}</output>
          <input id="capBps" type="range" min={400} max={10_000} step={1} value={form.capBps} onChange={(event) => set("capBps", Number(event.target.value))} />
        </label>
        <label htmlFor="impactBps">
          Price impact <output>{bps(form.impactBps)}</output>
          <input id="impactBps" type="range" min={50} max={500} step={1} value={form.impactBps} onChange={(event) => set("impactBps", Number(event.target.value))} />
        </label>
        <label>
          Minimum sellable value ($)
          <input type="number" min={5_000} step={1_000} value={form.sellableMin} onChange={(event) => set("sellableMin", Number(event.target.value))} />
        </label>
        <label>
          Rank tokens by
          <select value={form.selectBy} onChange={(event) => set("selectBy", event.target.value as RuleForm["selectBy"])}>
            <option value="sellable">sellable value</option>
            <option value="market_cap">market cap</option>
          </select>
        </label>
        <details>
          <summary>Advanced filters</summary>
          <label>Minimum pool age (hours)
            <input type="number" min={72} value={form.poolAgeHMin} onChange={(e) => set("poolAgeHMin", Number(e.target.value))} />
          </label>
          <label>Minimum fully diluted value ($)
            <input type="number" min={0} placeholder="No minimum" value={form.fdvMin ?? ""} onChange={(e) => set("fdvMin", e.target.value ? Number(e.target.value) : undefined)} />
          </label>
          {!DEMO && <label>Include mints, one per line
            <textarea value={form.include.join("\n")} onChange={(e) => set("include", e.target.value.split("\n"))} />
          </label>}
          <label>Exclude mints, one per line
            <textarea value={form.exclude.join("\n")} onChange={(e) => set("exclude", e.target.value.split("\n"))} />
          </label>
        </details>
        <p className="muted">This cap needs at least {minConstituents(form.capBps)} eligible tokens.</p>
        {refused.map((problem) => (
          <p key={problem} className="error" role="alert">
            {problem}
          </p>
        ))}
        {DEMO ? null : !session.enabled ? (
          <p className="muted">Publishing requires Privy sign-in on this deployment.</p>
        ) : !session.signedIn ? (
          <button type="button" onClick={session.login} disabled={!session.ready}>
            Sign in to preview and publish
          </button>
        ) : !selection ? (
          <button type="button" onClick={() => { setPreviewError(""); setRequested(rule); }} disabled={!!refused.length || measuring || !!state.done}>
            {measuring ? "Measuring…" : "Preview rule"}
          </button>
        ) : (
          <button type="button" onClick={onPublish} disabled={state.busy || !!state.done || !!refused.length || !name.trim() || nameTooLong || !session.wallet.address || !selection.active}>
            {state.busy ? "Publishing…" : state.done ? "Published" : "Publish"}
          </button>
        )}
        </fieldset>
        {!DEMO && session.signedIn && !session.wallet.address && <p role="status">Finish setting up your Solana wallet to publish.</p>}
        {state.error && (
          <p className="error" role="alert">
            {state.error}
          </p>
        )}
        {state.done && (
          <p role="status">
            Confirmed on Solana as index {state.done.id}. <a href={`https://explorer.solana.com/tx/${state.done.signature}?cluster=devnet`}>View transaction</a>. {live ? <a href={`/i/${state.done.id}`}>Open live index</a> : "Waiting for the first rollup level."}
          </p>
        )}
      </form>
      <aside>
        {previewError && <p role="alert" className="error">{previewError} {MARKET && <button type="button" className="text-button" onClick={() => refresh(n => n + 1)}>Retry</button>}</p>}
        {!selection || !preview ? (
          <p className="muted" role="status">{state.done ? "The signed rule is recorded on Solana." : previewError ? "Adjust the rule or retry the preview." : measuring ? "Measuring the sector…" : "Preview the rule to see constituent weights."}</p>
        ) : (
          <>
            <div className="headline">
              <h2>{selection.constituents.length} {selection.constituents.length === 1 ? "token" : "tokens"}</h2>
              {selection.active && <button className="secondary" type="button" onClick={() => setBaseline(baseline ? null : preview)}>
                {baseline ? "Clear comparison" : "Pin for comparison"}
              </button>}
            </div>
            {MARKET && <p className="muted">Reserve estimate · {new Date(preview.snapshot.asOf * 1000).toISOString().slice(11,19)} UTC</p>}
            <p className="muted">{usd(selection.sellableUsd)} sellable of {usd(selection.marketCapUsd)} ({pct(selection.sellableShare)}).</p>
            {!selection.active && <p role="alert" className="error">Too few tokens to allocate 100%. Raise the cap or loosen the filters.</p>}
            {reference && delta && baseline && <section className="comparison" aria-live="polite">
              <strong>{pinnedSector ? `Pinned · ${pinnedSector}` : "Pinned rule"}</strong> · Top {baseline.params.topN}, {bps(baseline.params.capBps)} cap, {bps(baseline.params.impactBps)} impact
              {MARKET && <p>Both rules use the same market snapshot.</p>}
              <p>{usd(reference.sellableUsd)} {MARKET ? "sellable under the pinned rule" : "originally sellable"}. The new rule adds {delta.added.length} and removes {delta.removed.length}. {bps(delta.turnoverBps)} of the allocation changes.</p>
              {delta.added.length > 0 && <p>Added · {delta.added.map(c => c.symbol || short(c.mint)).join(", ")}</p>}
              {delta.removed.length > 0 && <p>Removed · {delta.removed.map(c => c.symbol || short(c.mint)).join(", ")}</p>}
            </section>}
            {selection.active && <IndexChart points={preview.history} />}
            <Weights rows={selection.constituents} />
            {selection.dropped.length > 0 && <details>
              <summary>Excluded tokens ({selection.dropped.length})</summary>
              <ul>{selection.dropped.map((t) => <li key={t.mint}>{t.symbol} · {t.reason.replace(/_/g, " ")}</li>)}</ul>
            </details>}
            <Attribution />
          </>
        )}
        <details>
          <summary>Rule JSON</summary>
          <pre>{rule}</pre>
          {!refused.length && <div className="headline">
            <CopyButton key={rule} text={rule} label="Copy rule" />
            <a href={`/create#rule=${encodeURIComponent(rule)}`} target="_blank" rel="noreferrer">Open this draft in a new tab</a>
          </div>}
        </details>
      </aside>
    </div>
  );
}

export default function Create() {
  return (
    <Auth>
      <h1>{DEMO ? "Preview an index" : "Publish an index"}</h1>
      <p className="lede">Pin a set of weights, then change the rule to see which tokens move in or out.</p>
      <Composer />
    </Auth>
  );
}
