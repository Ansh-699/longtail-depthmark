import { Attribution } from "../../components/attribution";
import { IndexChart } from "../../components/index-chart";
import { LiveLevel } from "../../components/live-level";
import { idOf, index, note } from "../../lib/api";
import { bps, pct, short, usd } from "../../lib/format";

export default async function IndexPage({ params }: { params: Promise<{ slug: string }> }) {
  const id = idOf((await params).slug);
  const view = id === null ? null : await index(id);
  if (!view || id === null) return <p>There is no such index.</p>;
  const selection = view.snapshot?.selection;
  const weekly = await note(id);
  const impact = view.snapshot ? bps(view.snapshot.impactBps) : "2%";
  const origin = process.env.NEXT_PUBLIC_SITE_URL ?? "";
  const embed = `<iframe src="${origin}/embed/${id}" width="480" height="260" style="border:0" title="${view.name} on Depthmark"></iframe>`;
  const byWeight = [...(selection?.constituents ?? [])].sort((a, b) => b.wSellBps - a.wSellBps);
  const pools = new Map(view.snapshot?.tokens.map((token) => [token.mint, token.pools.filter((pool) => pool.sellableUsd > 0)]));
  return (
    <>
      <h1>
        {view.name} {view.status !== "active" && <span className="badge">{view.status}</span>}
      </h1>
      <LiveLevel id={id} initial={view.level} />
      <div className="split">
        <IndexChart points={view.history} />
        {selection && (
          <aside className="panel">
            <p className="big">{usd(selection.marketCapUsd)}</p>
            <p className="muted">market cap of its {selection.constituents.length} tokens</p>
            <p className="big">{usd(selection.sellableUsd)}</p>
            <p className="muted">
              sellable at {impact} impact: {pct(selection.sellableShare)} of it
            </p>
            <p>
              Weights differ from cap weights by <strong>{pct(selection.activeShare, 1)}</strong>.
            </p>
            <Attribution />
          </aside>
        )}
      </div>

      <h2>Constituents</h2>
      {byWeight.length === 0 ? (
        <p className="muted">No weights yet.</p>
      ) : (
        <table>
          <thead>
            <tr>
              <th>Token</th>
              <th>Sellable weight</th>
              <th>Cap weight</th>
              <th>Sellable</th>
              <th>Market cap</th>
              <th>Exit ratio</th>
              <th>Pools</th>
            </tr>
          </thead>
          <tbody>
            {byWeight.map((c) => (
              <tr key={c.mint}>
                <td>
                  <a href={`/token/${c.mint}`}>{c.symbol || short(c.mint)}</a>
                </td>
                <td className="num">{bps(c.wSellBps)}</td>
                <td className="num">{bps(c.wCapBps)}</td>
                <td className="num">{usd(c.sellableUsd)}</td>
                <td className="num">{usd(c.marketCapUsd)}</td>
                <td className="num">{pct(c.exitRatio)}</td>
                <td className="num">{pools.get(c.mint)?.length ?? 0}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {selection && selection.dropped.length > 0 && (
        <p className="muted">
          Left out: {selection.dropped.map((d) => `${d.symbol || short(d.mint)} (${d.reason.replace(/_/g, " ")})`).join(", ")}.
        </p>
      )}

      {weekly && (
        <section className="note">
          <h2>{weekly.headline}</h2>
          <p>{weekly.body}</p>
          <ul>
            {weekly.figures.map((figure) => (
              <li key={figure}>{figure}</li>
            ))}
          </ul>
          <p className="muted">Written by a language model from this index's figures; every number in it is checked against them.</p>
        </section>
      )}

      <h2>Rule</h2>
      <pre>{view.rule}</pre>
      <p className="muted">
        Published on Solana as <code>{view.spec}</code>, weights at epoch {view.epoch}. Anyone can recompute the index from it.
      </p>

      <h2>Embed</h2>
      <pre>{embed}</pre>
    </>
  );
}
