"use client";
import { useEffect, useMemo, useState } from "react";

import { Attribution } from "../components/attribution";
import { CategoryPicker, useCategories } from "../components/category-picker";
import { CopyButton } from "../components/copy-button";
import { PlacesLine, SponsorLine, sponsorRefusal, useSponsor, WalletChoice } from "../components/publish-panel";
import { Weights } from "../components/weights";
import { compareWeights } from "../lib/analysis";
import { IndexChart } from "../components/index-chart";
import { DEMO, type Preview } from "../lib/api";
import { unknownCategories } from "../lib/categories";
import { bps, onDevnet, pct, short, usd } from "../lib/format";
import { PUBLISHES } from "../lib/mode";
import { publish, type Published } from "../lib/publish";
import { canonical, DEFAULT_RULE, editableRule, minConstituents, problems, type RuleForm } from "../lib/rule";
import { SessionProvider, useSession } from "../lib/session";

// The fixture demo's three invented sectors.
const SECTORS = new Map([
  ["artificial-intelligence", "AI agents"],
  ["sample-cloud-compute", "Cloud compute"],
  ["sample-data-networks", "Data networks"],
]);

const initial: RuleForm = { ...DEFAULT_RULE, categories: ["artificial-intelligence"] };

/** What the service says of a published index while it is not live yet. */
interface Progress {
  status: string;
  waiting: string | null;
  live: boolean;
}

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
  const [progress, setProgress] = useState<Progress | null>(null);
  const [state, setState] = useState<{ busy?: boolean; note?: string; error?: string; done?: Published }>({});
  // The sector is one of CoinGecko's categories: the fixture demo has its own three.
  const catalog = useCategories(!DEMO);
  const refused = useMemo(() => [
    ...problems(form),
    ...unknownCategories(catalog.list ?? [], catalog.list ? form.categories : []).map((id) => `“${id}” is not a CoinGecko category. Remove it.`),
  ], [form, catalog.list]);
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
    if (!baseline || DEMO) return;
    const expiry = setTimeout(() => setBaseline(null), (baseline.snapshot.asOf + 600) * 1000 - Date.now());
    return () => clearTimeout(expiry);
  }, [baseline]);

  useEffect(() => {
    if (DEMO || !preview) return;
    const expiry = setTimeout(() => {
      setRequested("");
      setPreview(null);
      if (!state.done) setPreviewError("The ten-minute preview expired. Preview the rule again to refresh the weights.");
    }, (preview.snapshot.asOf + 600) * 1000 - Date.now());
    return () => clearTimeout(expiry);
  }, [preview, state.done]);

  // No sign-in: anyone may measure a rule.
  const measuring = !refused.length && (DEMO || requested === rule);
  useEffect(() => {
    if (!measuring || state.done) return;
    const controller = new AbortController();
    const timer = setTimeout(async () => {
      try {
        const response = await fetch("/api/preview", {
          method: "POST", signal: controller.signal,
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ rule }),
        });
        const result = await response.json().catch(() => null);
        if (!response.ok || !result) throw new Error(result?.error || "Preview failed. Please retry.");
        if (result.canonicalRule !== rule) throw new Error("The preview returned a different rule.");
        if (!controller.signal.aborted) {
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
  }, [rule, measuring, state.done]); // eslint-disable-line react-hooks/exhaustive-deps

  // The index appears in the service a pass after Solana confirms it, and is live once it has weights and a level.
  useEffect(() => {
    const done = state.done;
    if (!done) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setInterval> | undefined;
    const poll = async () => {
      try {
        const response = await fetch(`/api/index/${done.id}`, { signal: controller.signal, cache: "no-store" });
        if (!response.ok) return;
        const { index } = await response.json();
        if (index?.spec !== done.spec) return;
        const live = index.status === "active" && !!index.level;
        setProgress({ status: String(index.status), waiting: typeof index.waiting === "string" ? index.waiting : null, live });
        if (live) clearInterval(timer);
      } catch { /* A confirmed index may take a few passes to appear. */ }
    };
    void poll();
    timer = setInterval(poll, 5_000);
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
      // A browser wallet has no token: its signature on the transaction is what the relay checks.
      const done = await publish(form, name.trim(), session.wallet, {
        token: await session.token(),
        onRebuild: () => setState({ busy: true, note: "Another publish took that index id. Reading the next one: your wallet will ask you to sign once more." }),
      });
      setState({ done });
    } catch (error) {
      setState({ error: error instanceof Error ? error.message : String(error) });
      checkSponsor((n) => n + 1);
    }
  }

  const selection = !refused.length && preview?.canonicalRule === rule ? preview.snapshot.selection : null;
  // Who pays and whether the service has a place: asked when the page opens, so a visitor knows before
  // previewing or connecting, again once a preview shows there is something to publish, and after a refusal.
  const [sponsorRevision, checkSponsor] = useState(0);
  const { sponsor, failed: sponsorFailed } = useSponsor(PUBLISHES && !state.done, `${sponsorRevision}:${!!selection?.active}`);
  const reference = baseline?.snapshot.selection;
  const pinnedSector = DEMO && baseline ? SECTORS.get(editableRule(baseline.canonicalRule)?.categories[0] ?? "") : null;
  const delta = reference && selection?.active ? compareWeights(reference.constituents, selection.constituents) : null;
  const nameTooLong = new TextEncoder().encode(name.trim()).length > 32;
  return (
    <>
    {PUBLISHES && !state.done && <PlacesLine sponsor={sponsor} />}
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
          <p className="sample">Invented prices and pools. Change sectors to compare the same rule across markets.</p>
          <label>Sample sector
            <select value={form.categories[0]} onChange={event => set("categories", [event.target.value])}>
              {[...SECTORS].map(([key, name]) => <option key={key} value={key}>{name}</option>)}
            </select>
          </label>
        </> : (
        <CategoryPicker catalog={catalog} chosen={form.categories} onChange={(next) => set("categories", next)} />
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
        {DEMO ? null : !selection ? (
          <button type="button" onClick={() => { setPreviewError(""); setRequested(rule); }} disabled={!!refused.length || measuring || !!state.done}>
            {measuring ? "Measuring…" : "Preview rule"}
          </button>
        ) : !selection.active ? null : !PUBLISHES ? (
          <p className="muted">Publishing is not configured on this deployment. It previews rules only.</p>
        ) : <>
          <SponsorLine sponsor={sponsor} failed={sponsorFailed} />
          {/* Nothing can be published while the relay's status refuses: no wallet is asked for. */}
          {!session.wallet.address ? !sponsorRefusal(sponsor) && <WalletChoice session={session} /> : <>
            <p className="muted">
              Creator: {session.name ?? "email wallet"} <a href={onDevnet(session.wallet.address)} title={session.wallet.address}>{short(session.wallet.address)}</a>
              {" · "}<button type="button" className="text-button" onClick={() => void session.disconnect()}>Disconnect</button>
            </p>
            {!name.trim() && !state.done && <p className="muted">Name the index to publish it.</p>}
            <button type="button" onClick={onPublish} disabled={state.busy || !!state.done || !name.trim() || nameTooLong || !!sponsorRefusal(sponsor)}>
              {state.busy ? "Publishing…" : state.done ? "Published" : "Publish"}
            </button>
          </>}
        </>}
        </fieldset>
        {state.note && <p role="status">{state.note}</p>}
        {state.error && (
          <p className="error" role="alert">
            {state.error}
          </p>
        )}
        {state.done && (
          <p role="status">
            Confirmed on Solana devnet as index {state.done.id}.{" "}
            <a href={`https://explorer.solana.com/tx/${state.done.signature}?cluster=devnet`}>View transaction</a>
            {" · "}<a href={onDevnet(state.done.spec)}>IndexSpec account</a>.{" "}
            {progress?.live ? <a href={`/i/${state.done.id}`}>Open the live index</a>
              : !progress ? "Waiting for the Depthmark service to read it from Solana."
              : progress.status === "draft" ? (
                progress.waiting === "capacity" ? "It is a draft waiting for capacity: the service is pricing as many indices as it can, and sets this one’s weights when a place is free."
                : progress.waiting ? `It is a draft, waiting for ${progress.waiting}.`
                : "It is a draft on Solana. Waiting for the service to set its weights.")
              : progress.status === "active" ? "Its weights are set. Waiting for the first level from the rollup."
              : `Its status on Solana is ${progress.status}.`}
          </p>
        )}
      </form>
      <aside>
        {previewError && <p role="alert" className="error">{previewError}</p>}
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
            <p className="muted">{DEMO ? usd(selection.sellableUsd) : <>Estimated {usd(selection.sellableUsd)}</>} sellable at {bps(preview.snapshot.impactBps)} impact, of {usd(selection.marketCapUsd)} market cap ({pct(selection.sellableShare)}).{!DEMO && " Pin a preview to compare it with another rule."}</p>
            {!selection.active && <p role="alert" className="error">Too few tokens to allocate 100%. Raise the cap or loosen the filters.</p>}
            {reference && delta && baseline && <section className="comparison" aria-live="polite">
              <strong>{pinnedSector ? `Pinned · ${pinnedSector}` : "Pinned rule"}</strong> · Top {baseline.params.topN}, {bps(baseline.params.capBps)} cap, {bps(baseline.params.impactBps)} impact
              <p>{usd(reference.sellableUsd)} originally sellable{!DEMO && " (estimate)"}. The new rule adds {delta.added.length} and removes {delta.removed.length}. {bps(delta.turnoverBps)} of the allocation changes.</p>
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
    </>
  );
}

/** What the page is for, before anything is asked of the visitor. */
const LEDE = DEMO ? "Pin a set of weights, then change the rule to see which tokens move in or out."
  : PUBLISHES ? "Publish your own index on Solana devnet in three steps. Preview a rule: no wallet is needed. Connect a wallet set to devnet. Publish: the site’s sponsor wallet pays the transaction fee and the rent in devnet SOL, so your wallet needs none."
  : "Preview a rule: pick CoinGecko categories, set the cap and the filters, and see which tokens the rule selects and with what weights. This deployment does not publish.";

export default function Create() {
  const page = <>
    <h1>{PUBLISHES ? "Publish an index" : "Preview an index"}</h1>
    <p className="lede">{LEDE}</p>
    <Composer />
  </>;
  // The fixture demo has nothing to sign and loads no wallet code.
  return DEMO ? page : <SessionProvider>{page}</SessionProvider>;
}
