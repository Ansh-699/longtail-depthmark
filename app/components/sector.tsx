import { Attribution } from "./attribution";
import { CopyButton } from "./copy-button";
import { IndexChart } from "./index-chart";
import { LiveLevel } from "./live-level";
import { Weights } from "./weights";
import type { Holding, IndexView, Note } from "../lib/api";
import { CLIENT, DEMO } from "../lib/mode";
import { Venues } from "./pools";
import { holdings, reweighted, shift, totals, venues } from "../lib/analysis";
import { bps, onDevnet, pct, short, usd, utcDate, utcTime } from "../lib/format";

export function Sector({ view, weekly }: { view: IndexView; weekly: Note | null }) {
  const { id } = view;
  const selection = view.snapshot?.selection;
  const impact = bps(view.snapshot?.impactBps ?? view.impactBps ?? 200);
  const origin = (process.env.NEXT_PUBLIC_SITE_URL ?? "").replace(/\/$/, "");
  const embed = `<iframe src="${origin}/embed/${id}" width="480" height="280" style="border:0" title="Depthmark index ${id}"></iframe>`;
  // The fixture demo has no chain, and a service older than the `weights` field cannot say what Solana holds.
  const onChain = !DEMO && Array.isArray(view.weights);
  const rows: Holding[] = onChain ? holdings(view.weights ?? [], view.snapshot) : selection?.constituents ?? [];
  // Between rebalances the latest measurement can pick other weights than the ones the level uses.
  const differs = onChain && rows.length > 0 && !!selection?.active && reweighted(rows, selection.constituents);
  const sums = differs ? totals(rows) : selection;
  const changes = rows.filter((row) => shift(row) !== 0).sort((a, b) => Math.abs(shift(b)) - Math.abs(shift(a))).slice(0, 4);
  const pools = Object.fromEntries((view.snapshot?.tokens ?? []).map((token) => [token.mint, token.pools.filter((pool) => pool.sellableUsd > 0).length]));
  const spec = view.accounts?.spec ?? view.spec;
  return (
    <>
      <a className="back" href="/">‹ All indices</a>
      <div className="headline">
        <h1>{view.name} {view.status !== "active" && <span className="badge">{view.status}{view.status === "draft" && view.waiting === "capacity" && " · waiting for capacity"}</span>}</h1>
        <a className="secondary" href={`/create#rule=${encodeURIComponent(view.rule)}`}>Adjust this rule</a>
      </div>
      {!DEMO && view.status === "draft" && <p className="muted">
        The rule is on Solana and has no weights yet.{view.waiting === "capacity" && " The service is pricing as many indices as it can; this one waits for a place."}
      </p>}
      {!DEMO && view.status === "suspended" && <p className="muted">
        {view.pinned ? "Suspended on Solana; the rule stays there." : "Sponsored window ended; the rule stays on Solana."}
      </p>}
      <LiveLevel id={id} initial={view.level} accounts={DEMO ? undefined : { ...view.accounts, spec }} maxAgeS={view.maxAgeS ?? undefined} />
      <div className="split overview">
        <IndexChart points={view.history} weights={DEMO ? undefined : differs || !onChain ? "measured" : "onchain"} />
        {sums && (
          <aside className="breakdown">
            <dl>
              <div><dt>Sellable at {impact} impact{!DEMO && " (estimate)"}</dt><dd>{usd(sums.sellableUsd)}</dd></div>
              <div><dt>Market cap</dt><dd>{usd(sums.marketCapUsd)}</dd></div>
              <div><dt>Sellable share</dt><dd>{pct(sums.sellableShare)}</dd></div>
              <div><dt>Active share</dt><dd>{pct(sums.activeShare, 1)}</dd></div>
            </dl>
            {changes.length > 0 && <div className="shifts">
              <h3>Largest weight shifts</h3>
              {changes.map((row) => (
                <div key={row.mint}>
                  <a href={`/token/${row.mint}?index=${id}`}>{row.symbol || short(row.mint)}</a>
                  <span className="balance"><i style={{
                    width: Math.abs(shift(row) / shift(changes[0])) * 50 + "%",
                    [shift(row) > 0 ? "left" : "right"]: "50%",
                    background: shift(row) > 0 ? "var(--accent)" : "var(--twin)",
                  }} /></span>
                  <span>{shift(row) > 0 && "+"}{(shift(row) / 100).toFixed(2)} pp</span>
                </div>
              ))}
            </div>}
          </aside>
        )}
      </div>
      {view.snapshot && <Venues key={id} amounts={venues(rows, view.snapshot.tokens)} rows={rows}
        tokens={view.snapshot.tokens} indexId={id} impact={impact} />}
      <h2>{onChain
        ? <>Weights on Solana devnet · epoch {view.epoch}{view.rebalancedAt > 0 && <> · set {utcDate(view.rebalancedAt)}</>}</>
        : DEMO ? "Constituents" : "Constituents of the latest measurement"}</h2>
      {!DEMO && !onChain && <p className="muted">This service does not report the weights stored on Solana. The table shows what the latest depth measurement selected.</p>}
      {differs && <p className="muted">
        These weights {view.rebalancedAt > 0 ? <>date from {utcTime(view.rebalancedAt)}</> : "are older than the latest measurement"} and were set from the depth measured then.
        {" "}The sellable values in the table come from the latest measurement{view.snapshot && <> ({utcTime(view.snapshot.asOf)})</>}, which would give different weights: a weight that would change has the new one under it.
        {" "}An estimate can change a lot between two measurements, most for a pool measured from its trades.
        {view.pinned !== false && " New weights are set once a week, at the first measurement after Monday 00:00 UTC that is at least 6 days after the last set."}
      </p>}
      {onChain && rows.length > 0 && typeof view.capBps === "number" && <p className="muted">
        No sellable weight may exceed this rule’s {bps(view.capBps)} cap. A token above the cap is held at the cap, and the other tokens share the rest in proportion to their sellable value.
      </p>}
      {!DEMO && <p className="muted">Tokens are mainnet tokens. Devnet holds no copies of them: the program stores each mint address as an identifier next to its posted price.</p>}
      {!rows.length ? <p className="muted">{onChain ? "No weights are set on Solana for this index." : "No weights yet."}</p> : <>
        <p className="muted">Shift is the sellable weight minus the cap weight, in percentage points.{!DEMO && " Sellable value, market cap and exit ratio are estimates from the latest depth measurement."} Select a token to test how losing a pool would affect its exit ratio.</p>
        <Weights rows={rows} indexId={id} pools={pools} latest={differs} />
        <Attribution />
      </>}
      {selection && selection.dropped.length > 0 && (
        <details>
          <summary>Excluded tokens ({selection.dropped.length})</summary>
          {!DEMO && <p className="muted">Sellable values are estimates from the latest depth measurement.</p>}
          <ul>{selection.dropped.map((d) => (
            <li key={d.mint}><a href={`/token/${d.mint}?index=${id}`}>{d.symbol || short(d.mint)}</a> · {usd(d.sellableUsd)} sellable · {d.reason.replace(/_/g, " ")}</li>
          ))}</ul>
        </details>
      )}
      {weekly && (
        <section className="note">
          <h2>{weekly.headline}</h2>
          <p>{weekly.body}</p>
          <ul>{weekly.figures.map((figure) => <li key={figure}>{figure}</li>)}</ul>
          <p className="muted">AI-generated note. We check each figure against the index data.</p>
        </section>
      )}
      <details>
        <summary>Rule and publication</summary>
        <pre>{view.rule}</pre>
        <CopyButton text={view.rule} label="Copy rule" />
        <p className="muted">
          {DEMO ? "Sample rule. No index was published on Solana." :
            <>Weights at epoch {view.epoch}. <a href={onDevnet(spec)}>View the index on Solana devnet</a></>}
        </p>
      </details>
      {/* The hosted Worker does not serve /embed yet: no link to a page that is not there. */}
      {!CLIENT && <details>
        <summary>Embed this chart</summary>
        <a href={`/embed/${id}`}>Preview this embed</a>
        <pre>{embed}</pre><CopyButton text={embed} label="Copy embed" />
      </details>}
    </>
  );
}
