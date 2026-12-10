"use client";
import { useEffect, useMemo, useState } from "react";

import { Attribution } from "../components/attribution";
import { IndexChart } from "../components/index-chart";
import { API, type Preview } from "../lib/api";
import { bps, pct, usd } from "../lib/format";
import { Auth, useSession } from "../lib/privy";
import { publish, type Published } from "../lib/publish";
import { canonical, DEFAULT_RULE, problems, type RuleForm } from "../lib/rule";

// CoinGecko category ids the form offers; any id can be typed.
const CATEGORIES = ["artificial-intelligence", "solana-meme-coins", "tokenized-stock", "depin", "real-world-assets-rwa"];

function Composer() {
  const session = useSession();
  const [form, setForm] = useState<RuleForm>({ ...DEFAULT_RULE, categories: [CATEGORIES[0]] });
  const [name, setName] = useState("");
  const [preview, setPreview] = useState<Preview | null>(null);
  const [state, setState] = useState<{ busy?: boolean; error?: string; done?: Published }>({});
  const refused = useMemo(() => problems(form), [form]);
  const rule = useMemo(() => canonical(form), [form]);
  const set = <K extends keyof RuleForm>(key: K, value: RuleForm[K]) => setForm((old) => ({ ...old, [key]: value }));

  // The preview follows the form, half a second behind the last change.
  useEffect(() => {
    if (refused.length || !session.signedIn) return;
    const timer = setTimeout(async () => {
      const token = await session.token();
      const response = await fetch(`${API}/api/preview`, { method: "POST", headers: { "content-type": "application/json", authorization: `Bearer ${token}` }, body: JSON.stringify({ rule }) }).catch(() => null);
      setPreview(response?.ok ? ((await response.json()) as Preview) : null);
    }, 500);
    return () => clearTimeout(timer);
  }, [rule, refused.length, session.signedIn]); // eslint-disable-line react-hooks/exhaustive-deps

  async function onPublish() {
    setState({ busy: true });
    try {
      const token = await session.token();
      if (!token) throw new Error("Sign in first.");
      setState({ done: await publish(form, name.trim(), session.wallet, token) });
    } catch (error) {
      setState({ error: error instanceof Error ? error.message : String(error) });
    }
  }

  const selection = preview?.snapshot.selection;
  return (
    <div className="split">
      <form onSubmit={(event) => event.preventDefault()}>
        <label>
          Name
          <input value={name} maxLength={32} onChange={(event) => setName(event.target.value)} placeholder="AI agents" />
        </label>
        <fieldset>
          <legend>Sector</legend>
          {CATEGORIES.map((category) => (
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
        <label>
          Tokens: top {form.top}
          <input type="range" min={5} max={25} value={form.top} onChange={(event) => set("top", Number(event.target.value))} />
        </label>
        <label>
          Cap per token: {bps(form.capBps)}
          <input type="range" min={400} max={10_000} step={100} value={form.capBps} onChange={(event) => set("capBps", Number(event.target.value))} />
        </label>
        <label>
          Price impact: {bps(form.impactBps)}
          <input type="range" min={50} max={500} step={50} value={form.impactBps} onChange={(event) => set("impactBps", Number(event.target.value))} />
        </label>
        <label>
          Sellable floor, dollars
          <input type="number" min={5_000} step={1_000} value={form.sellableMin} onChange={(event) => set("sellableMin", Number(event.target.value))} />
        </label>
        <label>
          Weight by
          <select value={form.weightBy} onChange={(event) => set("weightBy", event.target.value as RuleForm["weightBy"])}>
            <option value="sellable">sellable value</option>
            <option value="market_cap">market cap</option>
          </select>
        </label>
        {refused.map((problem) => (
          <p key={problem} className="error" role="alert">
            {problem}
          </p>
        ))}
        {!session.enabled ? (
          <p className="muted">Sign-in is not configured on this deployment: the rule can be composed, not previewed or published.</p>
        ) : !session.signedIn ? (
          <button type="button" onClick={session.login} disabled={!session.ready}>
            Sign in to preview and publish
          </button>
        ) : (
          <button type="button" onClick={onPublish} disabled={state.busy || refused.length > 0 || !name.trim() || !selection?.active}>
            {state.busy ? "Publishing…" : "Publish"}
          </button>
        )}
        {state.error && (
          <p className="error" role="alert">
            {state.error}
          </p>
        )}
        {state.done && (
          <p role="status">
            Published as index {state.done.id}. Its level starts within a minute. <a href={`/i/${state.done.id}`}>Open it</a>
          </p>
        )}
      </form>
      <aside>
        {!selection ? (
          <p className="muted">The preview appears here.</p>
        ) : (
          <>
            <p>
              <strong>{selection.constituents.length} tokens</strong>
              {!selection.active && ": too few for this cap, the index would be suspended."} {usd(selection.sellableUsd)} sellable of {usd(selection.marketCapUsd)} ({pct(selection.sellableShare)}).
            </p>
            <IndexChart points={preview.history} width={480} height={180} />
            <table>
              <thead>
                <tr>
                  <th>Token</th>
                  <th>Sellable weight</th>
                  <th>Cap weight</th>
                  <th>Sellable</th>
                </tr>
              </thead>
              <tbody>
                {[...selection.constituents].sort((a, b) => b.wSellBps - a.wSellBps).map((c) => (
                  <tr key={c.mint}>
                    <td>{c.symbol}</td>
                    <td className="num">{bps(c.wSellBps)}</td>
                    <td className="num">{bps(c.wCapBps)}</td>
                    <td className="num">{usd(c.sellableUsd)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            <Attribution />
          </>
        )}
        <pre>{rule}</pre>
      </aside>
    </div>
  );
}

export default function Create() {
  return (
    <Auth>
      <h1>Publish an index</h1>
      <Composer />
    </Auth>
  );
}
