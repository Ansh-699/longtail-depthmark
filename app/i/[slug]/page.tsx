import { Attribution } from "../../components/attribution";
import { CopyButton } from "../../components/copy-button";
import { IndexChart } from "../../components/index-chart";
import { LiveLevel } from "../../components/live-level";
import { Weights } from "../../components/weights";
import { DEMO, idOf, index, note } from "../../lib/api";
import { Venues } from "../../components/pools";
import { shift, venues } from "../../lib/analysis";
import { bps, pct, short, usd } from "../../lib/format";

export default async function IndexPage({ params }: { params: Promise<{ slug: string }> }) {
  const id = idOf((await params).slug);
  const view = id === null ? null : await index(id);
  if (!view || id === null) return <p>Index unavailable. <a href="/">Browse all indices</a></p>;
  const selection = view.snapshot?.selection;
  const weekly = DEMO ? null : await note(id);
  const impact = view.snapshot ? bps(view.snapshot.impactBps) : "2%";
  const origin = (process.env.NEXT_PUBLIC_SITE_URL ?? "").replace(/\/$/, "");
  const embed = `<iframe src="${origin}/embed/${id}" width="480" height="280" style="border:0" title="Depthmark index ${id}"></iframe>`;
  const rows = selection?.constituents ?? [];
  const changes = rows.filter((row) => shift(row) !== 0).sort((a, b) => Math.abs(shift(b)) - Math.abs(shift(a))).slice(0, 4);
  const pools = Object.fromEntries((view.snapshot?.tokens ?? []).map((token) => [token.mint, token.pools.filter((pool) => pool.sellableUsd > 0).length]));
  return (
    <>
      <a className="back" href="/">‹ All indices</a>
      <div className="headline">
        <h1>{view.name} {view.status !== "active" && <span className="badge">{view.status}</span>}</h1>
        <a className="secondary" href={`/create#rule=${encodeURIComponent(view.rule)}`}>Adjust this rule</a>
      </div>
      <LiveLevel id={id} initial={view.level} />
      <div className="split overview">
        <IndexChart points={view.history} />
        {selection && (
          <aside className="breakdown">
            <dl>
              <div><dt>Sellable at {impact} impact</dt><dd>{usd(selection.sellableUsd)}</dd></div>
              <div><dt>Market cap</dt><dd>{usd(selection.marketCapUsd)}</dd></div>
              <div><dt>Sellable share</dt><dd>{pct(selection.sellableShare)}</dd></div>
              <div><dt>Active share</dt><dd>{pct(selection.activeShare, 1)}</dd></div>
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
      <h2>Constituents</h2>
      {!rows.length ? <p className="muted">No weights yet.</p> : <>
        <p className="muted">Shift is the sellable weight minus the cap weight, in percentage points. Select a token to test how losing a pool would affect its exit ratio.</p>
        <Weights rows={rows} indexId={id} pools={pools} />
        <Attribution />
      </>}
      <Venues amounts={venues(rows, view.snapshot?.tokens ?? [])} />
      {selection && selection.dropped.length > 0 && (
        <details>
          <summary>Excluded tokens ({selection.dropped.length})</summary>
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
            <>Weights at epoch {view.epoch}. <a href={`https://explorer.solana.com/address/${view.spec}?cluster=devnet`}>View the index on Solana devnet</a></>}
        </p>
      </details>
      <details>
        <summary>Embed this chart</summary>
        <a href={`/embed/${id}`}>Preview this embed</a>
        <pre>{embed}</pre><CopyButton text={embed} label="Copy embed" />
      </details>
    </>
  );
}
